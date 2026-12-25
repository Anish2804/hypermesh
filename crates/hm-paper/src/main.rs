//! Paper trading on live data, and replays of recorded logs.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use clap::{Parser, Subcommand};
use futures::{SinkExt, StreamExt};
use hm_paper::engine::{Engine, Settings, Summary};
use hm_paper::feed::{Binance, Node, STREAM, snapshot};
use hm_paper::log::{Event, Kind, Writer, read};
use hm_paper::store::Store;
use hm_risk::Stop;
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::Message;

type Error = Box<dyn std::error::Error + Send + Sync>;

/// Simulated trading. Nothing here can place an order.
#[derive(Debug, Parser)]
struct Args {
    /// Changes a setting, for example `entry=500`.
    #[arg(long = "set", global = true, value_parser = setting)]
    set: Vec<(String, i64)>,
    /// Postgres URL. Without it, nothing is stored.
    #[arg(
        long,
        global = true,
        env = "PAPER_DATABASE_URL",
        hide_env_values = true
    )]
    database: Option<String>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Runs on recorded logs and prints the same as `hm-backtest`.
    Replay {
        /// Prints every fill.
        #[arg(long)]
        fills: bool,
        /// Event logs in order.
        #[arg(required = true)]
        logs: Vec<PathBuf>,
    },
    /// Runs on live market data and records it.
    Live {
        /// JSON-RPC endpoint of an Ethereum mainnet node. Only read from.
        #[arg(
            long,
            env = "PAPER_RPC_URL",
            default_value = "https://ethereum-rpc.publicnode.com"
        )]
        rpc: String,
        /// Where to record the events.
        #[arg(long, default_value = ".local/market/live.hmev")]
        log: PathBuf,
        /// Ends the session after this time.
        #[arg(long)]
        minutes: Option<u64>,
        /// The session ends when this file exists.
        #[arg(long)]
        kill_file: Option<PathBuf>,
    },
}

fn setting(text: &str) -> Result<(String, i64), String> {
    let (name, value) = text.split_once('=').ok_or("expected NAME=VALUE")?;
    Settings::default().set(name, 0)?;
    Ok((name.into(), value.parse().map_err(|_| "not a number")?))
}

#[tokio::main]
async fn main() -> Result<(), Error> {
    let args = Args::parse();
    let mut settings = Settings::default();
    for (name, value) in &args.set {
        settings.set(name, *value)?;
    }
    let database = args.database.as_deref();
    match args.command {
        Command::Replay { fills, logs } => replay(settings, database, &logs, fills).await,
        Command::Live {
            rpc,
            log,
            minutes,
            kill_file,
        } => {
            hm_telemetry::init(None)?;
            live(settings, database, rpc, &log, minutes, kill_file).await
        }
    }
}

fn run(settings: Settings, events: &[Event]) -> Result<(Engine, Summary), Error> {
    let (Some(first), Some(last)) = (events.first(), events.last()) else {
        return Err("no events".into());
    };
    let end = last.ts + 1;
    let mut engine = Engine::new(settings, first.ts, end).ok_or("impossible settings")?;
    for event in events {
        engine.on(event);
    }
    let summary = engine.finish(end);
    Ok((engine, summary))
}

async fn replay(
    settings: Settings,
    database: Option<&str>,
    logs: &[PathBuf],
    fills: bool,
) -> Result<(), Error> {
    let mut events = Vec::new();
    for log in logs {
        read(log, &mut events)?;
    }
    let (engine, summary) = run(settings.clone(), &events)?;
    if let Some(url) = database {
        let mut store = Store::start(url, "REPLAY", &settings).await?;
        store.add(&engine.decisions, &engine.fills).await?;
        store.finish(&summary).await?;
        eprintln!("session {}", store.session());
    }
    if fills {
        for f in &engine.fills {
            println!(
                "{} {} {} {} {} {} {}",
                f.ts, f.kind as u8, f.dir, f.price, f.qty, f.cost, f.cash
            );
        }
    }
    println!(
        "{:016x} profit {} fills {} samples {} halt {}",
        summary.hash,
        summary.profit,
        engine.fills.len(),
        summary.samples,
        match summary.halted {
            None => 0,
            Some(Stop::Loss) => 1,
            Some(Stop::Reverts) => 2,
        }
    );
    Ok(())
}

fn now() -> Result<i64, Error> {
    let since = SystemTime::now().duration_since(UNIX_EPOCH)?;
    Ok(i64::try_from(since.as_nanos())?)
}

/// Sends the state of each new block. Failed requests are tried again: a late block is a late block.
async fn follow(node: Node, blocks: mpsc::Sender<[Event; 2]>) {
    let mut last = 0;
    while !blocks.is_closed() {
        match node.newer(last).await {
            Ok(Some((number, events))) => {
                last = number;
                if blocks.send(events).await.is_err() {
                    return;
                }
            }
            Ok(None) => {}
            Err(error) => tracing::warn!(%error, "can't read the pool"),
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
}

async fn live(
    settings: Settings,
    database: Option<&str>,
    rpc: String,
    log: &Path,
    minutes: Option<u64>,
    kill_file: Option<PathBuf>,
) -> Result<(), Error> {
    let client = reqwest::Client::builder()
        .user_agent("hypermesh-build")
        .timeout(Duration::from_secs(5))
        .build()?;
    let (mut socket, _) = tokio_tungstenite::connect_async(STREAM).await?;
    let mut writer = Writer::create(log)?;
    let mut store = match database {
        Some(url) => Some(Store::start(url, "PAPER", &settings).await?),
        None => None,
    };
    let (sender, mut blocks) = mpsc::channel(4);
    tokio::spawn(follow(Node::new(client.clone(), rpc), sender));
    let mut book = tokio::spawn(async move { snapshot(&client).await });
    let mut book_started = false;
    let deadline = tokio::time::sleep(Duration::from_secs(60 * minutes.unwrap_or(60 * 24 * 365)));
    tokio::pin!(deadline);
    let mut second = tokio::time::interval(Duration::from_secs(1));
    let mut silent = 0;

    let mut feed = Binance::default();
    let mut engine: Option<Engine> = None;
    let mut last_ts = 0;
    let mut all_fills = Vec::new();
    // Every way out of this loop ends the session properly: the log and the position get closed.
    let reason = loop {
        let events = tokio::select! {
            () = &mut deadline => break Ok("time is up"),
            result = tokio::signal::ctrl_c() => break result.map(|()| "interrupted").map_err(Error::from),
            _ = second.tick() => {
                silent += 1;
                if kill_file.as_ref().is_some_and(|file| file.try_exists().unwrap_or(true)) {
                    break Ok("the kill file exists");
                }
                // The strategy must not act on a price that stands still because the feed is dead.
                if silent > 10 {
                    break Err("Binance has been silent for 10 s".into());
                }
                continue;
            }
            message = socket.next() => {
                silent = 0;
                match message {
                    Some(Ok(Message::Text(text))) => match feed.message(&text, now()?) {
                        Ok(events) => events,
                        Err(error) => break Err(error.into()),
                    },
                    Some(Ok(Message::Ping(data))) => {
                        if let Err(error) = socket.send(Message::Pong(data)).await {
                            break Err(error.into());
                        }
                        continue;
                    }
                    Some(Ok(_)) => continue,
                    Some(Err(error)) => break Err(error.into()),
                    None => break Err("Binance closed the connection".into()),
                }
            }
            result = &mut book, if !book_started => {
                book_started = true;
                let events = result.map_err(Error::from)
                    .and_then(|snapshot| Ok(feed.start(&snapshot?, now()?)?));
                match events {
                    Ok(events) => events,
                    Err(error) => break Err(error),
                }
            }
            Some(events) = blocks.recv() => {
                let time = now()?;
                events.map(|event| Event { ts: time, ..event }).to_vec()
            }
        };
        for mut event in events {
            // The system clock may be set back.
            event.ts = event.ts.max(last_ts);
            last_ts = event.ts;
            writer.push(&event)?;
            if engine.is_none() {
                engine = Engine::new(settings.clone(), event.ts, i64::MAX / 2);
            }
            engine.as_mut().ok_or("impossible settings")?.on(&event);
        }
        if let Some(engine) = &mut engine {
            for d in &engine.decisions {
                tracing::info!(action = d.action.name(), edge_sell = ?d.edges[0], edge_buy = ?d.edges[1], equity = d.equity, "decision");
            }
            if let Some(store) = &mut store {
                store.add(&engine.decisions, &engine.fills).await?;
            }
            engine.decisions.clear();
            all_fills.append(&mut engine.fills);
        }
    };
    let count = writer.finish()?;
    let mut engine = engine.ok_or("no data arrived")?;
    let summary = engine.finish(last_ts + 1);
    if let Some(store) = &mut store {
        store.add(&engine.decisions, &engine.fills).await?;
        store.finish(&summary).await?;
    }
    all_fills.append(&mut engine.fills);

    // The recorded log must lead to the same fills. Orders near the end differ, because only a replay
    // knows when the log ends.
    let mut events = Vec::new();
    read(log, &mut events)?;
    let (again, _) = run(settings, &events)?;
    let sure = last_ts - 40_000_000_000;
    let same = all_fills
        .iter()
        .filter(|f| f.ts < sure)
        .eq(again.fills.iter().filter(|f| f.ts < sure));
    let late = block_delays(&events);
    println!(
        "{}",
        serde_json::json!({
            "label": "PAPER. Simulated fills on live data.",
            "events": count,
            "seconds": (last_ts - events[0].ts) / 1_000_000_000,
            "fills": all_fills.len(),
            "profit": summary.profit,
            "halted": summary.halted.map(|stop| stop.to_string()),
            "replayGivesSameFills": same,
            "blockVisibleAfterMillis": {"n": late.len(), "p50": percentile(&late, 50), "p95": percentile(&late, 95)},
            "session": store.as_ref().map(Store::session),
        })
    );
    tracing::info!(reason = ?reason.as_ref().ok(), "session ended");
    if !same {
        return Err("the replay differs from the live run".into());
    }
    reason.map(|_| ())
}

/// How long after its own time each block's state arrived.
fn block_delays(events: &[Event]) -> Vec<i64> {
    let blocks = events.iter().filter(|e| e.kind == Kind::Gas).skip(1);
    let mut delays: Vec<_> = blocks.map(|e| (e.ts - e.source_ts) / 1_000_000).collect();
    delays.sort_unstable();
    delays
}

fn percentile(sorted: &[i64], p: usize) -> Option<i64> {
    sorted
        .get(sorted.len().saturating_sub(1) * p / 100)
        .copied()
}
