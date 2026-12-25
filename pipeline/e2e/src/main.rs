//! Pipeline run on a local chain (`scripts/pipeline.sh`). Every phase ends with an audit against the
//! chain, and the process fails if any audit finds a difference.

mod audit;
mod load;
mod services;
mod traffic;

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use alloy::primitives::U256;
use alloy::providers::{Provider, ext::AnvilApi};
use audit::{Audit, Auditor, Differences};
use clap::Parser;
use hm_e2e::deploy::{self, anvil_key};
use hm_e2e::{Error, Res};
use hm_stream::kafka::{Kafka, PARTITION, TIMEOUT};
use hm_stream::proto::{ChainRecord, Rollback, chain_record::Kind};
use hm_stream::registry::Registry;
use hm_stream::{now_ms, wire};
use hm_types::domains::SOLANA_LOCALNET;
use rdkafka::producer::{FutureProducer, FutureRecord};
use redis::AsyncCommands;
use serde_json::{Value, json};
use services::{ALL, Service, Services};
use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;
use traffic::{SOLVER, Traffic, USER};

/// Longest wait for the sinks. Normally they need milliseconds.
const LIMIT: Duration = Duration::from_secs(45);

/// Runs the pipeline against a local chain and checks the result.
#[derive(Debug, Parser)]
struct Args {
    /// RPC URL of an Anvil this run owns.
    #[arg(long)]
    evm_rpc: String,
    #[arg(long, default_value = "127.0.0.1:18092")]
    brokers: String,
    #[arg(long, default_value = "http://127.0.0.1:18085")]
    registry: String,
    /// Postgres server. The run creates and drops its own database there.
    #[arg(long, env = "DATABASE_URL", hide_env_values = true)]
    database_url: String,
    #[arg(long, env = "REDIS_URL", hide_env_values = true)]
    redis_url: String,
    /// Directory with `hm-indexer` and `hm-sink`.
    #[arg(long, default_value = "target/debug")]
    binaries: PathBuf,
    /// Foundry artifacts.
    #[arg(long, default_value = "contracts/evm/out")]
    artifacts: PathBuf,
    #[arg(long, default_value = ".local/pipeline")]
    logs: PathBuf,
    /// Reorgs of every depth from 1 to this one.
    #[arg(long, default_value_t = 12)]
    depth: u64,
    /// How often each depth is done.
    #[arg(long, default_value_t = 2)]
    repeat: u64,
    /// Blocks of the latency measurement.
    #[arg(long, default_value_t = 100)]
    latency_blocks: u64,
    /// SEED events of the load run. 0 skips it.
    #[arg(long, default_value_t = 200_000)]
    load_events: u64,
}

struct Run {
    traffic: Traffic,
    auditor: Auditor,
    services: Services,
    kafka: Kafka,
    schema: u32,
    /// Audits by phase.
    audits: BTreeMap<&'static str, Audit>,
}

impl Run {
    async fn audit(&mut self, phase: &'static str) -> Res<()> {
        self.auditor.caught_up(LIMIT).await?;
        let audit = self.auditor.audit().await?;
        tracing::info!(phase, events = audit.events, intents = audit.intents, differences = ?audit.differences);
        self.audits.insert(phase, audit);
        Ok(())
    }

    /// Reorgs of every depth, while the services are killed one after another.
    async fn reorgs_and_crashes(&mut self, depth: u64, repeat: u64) -> Res<u64> {
        let mut reorgs = 0u64;
        for round in 0..repeat {
            for depth in 1..=depth {
                // Never undo the deployment.
                for _ in 0..=depth.min(4) {
                    self.traffic.block().await?;
                }
                match (depth + round) % 3 {
                    // The reorg happens while a service is down.
                    0 => {
                        let service = ALL[usize::try_from(reorgs)? % ALL.len()];
                        self.services.kill(service).await?;
                        self.traffic.reorg(depth).await?;
                        self.services.start(service)?;
                    }
                    // A service dies right after it.
                    1 => {
                        self.traffic.reorg(depth).await?;
                        let service = ALL[usize::try_from(reorgs)? % ALL.len()];
                        self.services.crash(service).await?;
                    }
                    // The sinks have the old fork before it is replaced.
                    _ => {
                        self.auditor.caught_up(LIMIT).await?;
                        self.traffic.reorg(depth).await?;
                    }
                }
                reorgs += 1;
            }
        }
        Ok(reorgs)
    }

    /// Reads the whole topic again, into a filled TimescaleDB and an empty Redis.
    async fn replay(&mut self) -> Res<bool> {
        let before = (
            self.auditor.timescale_state(true).await?,
            self.auditor.redis_state().await?,
        );
        self.services.kill(Service::Timescale).await?;
        self.services.kill(Service::Redis).await?;
        let target: i64 = self.position().await?;
        sqlx::query("UPDATE chain_cursors SET next_offset = 0 WHERE chain = $1")
            .bind(&self.auditor.chain)
            .execute(&self.auditor.pool)
            .await?;
        self.auditor.clear_redis().await?;
        self.services.start(Service::Timescale)?;
        self.services.start(Service::Redis)?;
        let start = Instant::now();
        while self.position().await? < target {
            if start.elapsed() > LIMIT {
                return Err("the replay didn't finish".into());
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        self.auditor.caught_up(LIMIT).await?;
        let after = (
            self.auditor.timescale_state(true).await?,
            self.auditor.redis_state().await?,
        );
        Ok(before == after)
    }

    async fn position(&self) -> Res<i64> {
        let query = "SELECT next_offset FROM chain_cursors WHERE chain = $1";
        Ok(sqlx::query_scalar(query)
            .bind(&self.auditor.chain)
            .fetch_one(&self.auditor.pool)
            .await?)
    }

    /// Publishes the whole chain again from the node, as a backfill.
    async fn rebuild(&mut self) -> Res<bool> {
        let before = self.auditor.timescale_state(false).await?;
        let position = self.position().await?;
        self.services.kill(Service::Indexer).await?;
        self.services
            .start_with(Service::Indexer, &["--rewind-to", "0"])?;
        let start = Instant::now();
        while self.position().await? == position {
            if start.elapsed() > LIMIT {
                return Err("the rewind didn't start".into());
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        self.auditor.caught_up(LIMIT).await?;
        Ok(before == self.auditor.timescale_state(false).await?)
    }

    /// Messages no consumer can use, between valid ones. Returns the number of dead letters.
    async fn bad_messages(&mut self) -> Res<(usize, i64)> {
        let record = |chain: &str| ChainRecord {
            chain: chain.into(),
            kind: Some(Kind::Rollback(Rollback::default())),
        };
        // The two records would delete everything if they were applied.
        let own = record(&self.auditor.chain);
        let bad = [
            b"not a record".to_vec(),
            vec![],
            wire::encode(self.schema, &ChainRecord::default()),
            wire::encode(self.schema + 1_000, &own),
            wire::encode(self.schema, &record("evm-1")),
        ];
        let mut config = self.kafka.producer("unused");
        config.remove("transactional.id");
        let producer: FutureProducer = config.create()?;
        for payload in &bad {
            self.traffic.block().await?;
            let topic = self.kafka.topic(&self.auditor.chain);
            let message = FutureRecord::<(), _>::to(&topic)
                .partition(PARTITION)
                .payload(payload);
            producer.send(message, TIMEOUT).await.map_err(|(e, _)| e)?;
        }
        self.traffic.block().await?;
        self.auditor.caught_up(LIMIT).await?;
        let stored = sqlx::query_scalar("SELECT count(*) FROM dead_letters")
            .fetch_one(&self.auditor.pool)
            .await?;
        Ok((bad.len(), stored))
    }

    /// Next offset of the topic.
    fn topic_end(&self) -> Res<i64> {
        let consumer = self.kafka.consumer()?;
        let ends =
            tokio::task::block_in_place(|| self.kafka.watermarks(&consumer, &self.auditor.chain))?;
        Ok(ends.1)
    }

    /// Restarts the indexer and returns how far the topic grew with one more block. An indexer that
    /// doesn't find where it stopped would publish the whole chain again.
    async fn resume(&mut self) -> Res<i64> {
        self.auditor.caught_up(LIMIT).await?;
        let end = self.topic_end()?;
        self.services.crash(Service::Indexer).await?;
        self.traffic.block().await?;
        self.auditor.caught_up(LIMIT).await?;
        Ok(self.topic_end()? - end)
    }

    /// Runs two indexers of the same chain. The first one must stop when it next has something to
    /// publish, and nothing may be written twice.
    async fn second_indexer(&mut self) -> Res<()> {
        let mut first = self.services.second_indexer()?;
        let start = Instant::now();
        let status = loop {
            self.traffic.block().await?;
            tokio::time::sleep(Duration::from_millis(200)).await;
            if let Some(status) = first.try_wait()? {
                break status;
            }
            if start.elapsed() > Duration::from_secs(30) {
                return Err("the first indexer kept running".into());
            }
        };
        if status.success() {
            return Err("the first indexer ended without an error".into());
        }
        Ok(())
    }

    /// Makes both sinks skip a message. They must notice it, keep their state, and recover once the
    /// indexer publishes the blocks again. Returns the number of sinks that noticed.
    async fn lost_messages(&mut self) -> Res<usize> {
        self.auditor.caught_up(LIMIT).await?;
        let good = self.auditor.timescale_tip().await?.ok_or("no tip")?;
        self.services.kill(Service::Timescale).await?;
        self.services.kill(Service::Redis).await?;
        // Dead letters and transaction markers mean that the stored offset may not be a block's, so
        // skip until after the first of the new blocks.
        let end = self.topic_end()?;
        self.traffic.block().await?;
        let start = Instant::now();
        while self.topic_end()? < end + 2 {
            if start.elapsed() > LIMIT {
                return Err("the indexer didn't publish".into());
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        let skip = self.topic_end()?;
        for _ in 0..3 {
            self.traffic.block().await?;
        }
        sqlx::query("UPDATE chain_cursors SET next_offset = $2 WHERE chain = $1")
            .bind(&self.auditor.chain)
            .bind(skip)
            .execute(&self.auditor.pool)
            .await?;
        let key = format!("{}:chain:{}", self.auditor.prefix, self.auditor.chain);
        let _: u64 = self.auditor.redis.hset(key, "next", skip).await?;
        self.services.start(Service::Timescale)?;
        self.services.start(Service::Redis)?;
        let start = Instant::now();
        let mut noticed = 0;
        while noticed < 2 && start.elapsed() < LIMIT {
            tokio::time::sleep(Duration::from_millis(100)).await;
            noticed = self.auditor.gaps().await?;
        }
        if self.auditor.timescale_tip().await? != Some(good.clone())
            || self.auditor.redis_tip().await? != Some(good.clone())
        {
            return Err("a sink with a gap changed its state".into());
        }
        self.services.kill(Service::Indexer).await?;
        let to = good.0.to_string();
        self.services
            .start_with(Service::Indexer, &["--rewind-to", &to])?;
        Ok(noticed)
    }

    /// Time from just before a block is mined to the commit in each sink.
    async fn latency(&mut self, blocks: u64) -> Res<Value> {
        let mut mined = BTreeMap::new();
        for _ in 0..blocks {
            self.traffic.open().await?;
            let at = now_ms();
            self.traffic.mine().await?;
            mined.insert(self.traffic.origin.escrow.head().await?.0, at);
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        self.auditor.caught_up(LIMIT).await?;
        let (sql, redis) = self.auditor.latencies(&mined).await?;
        Ok(json!({"blocks": blocks, "timescaleMs": summary(&sql), "redisMs": summary(&redis)}))
    }
}

/// Nearest-rank percentiles of sorted samples.
fn summary(sorted: &[u64]) -> Value {
    let at = |percent: usize| sorted[(sorted.len() * percent).div_ceil(100).max(1) - 1];
    json!({"p50": at(50), "p95": at(95), "max": at(100)})
}

async fn load(run: &mut Run, args: &Args) -> Res<Value> {
    let events = load::publish(&run.kafka, run.schema, args.load_events).await?;
    let chain = std::mem::replace(&mut run.services.chain, load::CHAIN.into());
    run.services.kill(Service::Timescale).await?;
    run.services.start(Service::Timescale)?;
    let rate = load::timescale_rate(&run.auditor.pool, events).await?;
    let dashboard = load::dashboard(&run.auditor.pool, 200).await?;
    run.services.chain = chain;
    run.kafka.delete_topic(load::CHAIN).await?;
    Ok(json!({
        "data": "SEED", "events": events, "timescaleEventsPerSecond": rate,
        "dashboardQueryMicros": summary(&dashboard),
    }))
}

async fn setup(args: &Args, run_id: u64, pool: PgPool, database_url: String) -> Res<Run> {
    let committee = (1..=3).map(anvil_key).collect::<Res<Vec<_>>>()?;
    let signers: Vec<_> = committee.iter().map(|k| k.address()).collect();
    let domain = SOLANA_LOCALNET;
    let origin = deploy::origin(
        &args.evm_rpc,
        anvil_key(0)?,
        &args.artifacts,
        &signers,
        &[domain],
    )
    .await?;
    let (user_key, solver_key) = (anvil_key(USER)?, anvil_key(SOLVER)?);
    let user = origin.as_signer(user_key.clone()).await?;
    let amount = U256::from(1_000_000_000_000u64);
    origin.fund_user(&user, user_key.address(), amount).await?;
    origin.register_solver(solver_key.clone(), 10_000).await?;
    let solver = origin.as_signer(solver_key.clone()).await?;
    // From here a block is mined only when the run asks for it.
    let provider = origin.escrow.contract.provider();
    provider.anvil_set_auto_mine(false).await?;
    let chain = format!("evm-{}", provider.get_chain_id().await?);

    let prefix = format!("e2e{run_id}");
    let kafka = Kafka {
        brokers: args.brokers.clone(),
        prefix: prefix.clone(),
    };
    let schema = Registry::new(&args.registry).register().await?;
    let redis = redis::Client::open(args.redis_url.as_str())?;
    let auditor = Auditor {
        escrow: origin.escrow.clone(),
        contracts: vec![origin.escrow.origin.escrow, origin.registry],
        chain: chain.clone(),
        pool,
        redis: redis.get_multiplexed_async_connection().await?,
        prefix: prefix.clone(),
    };
    let escrow = origin.escrow.origin.escrow.to_string();
    let registry = origin.registry.to_string();
    let words = |words: &[&str]| words.iter().map(|w| (*w).to_owned()).collect::<Vec<_>>();
    let services = Services {
        binaries: args.binaries.clone(),
        logs: args.logs.clone(),
        common: words(&[
            "--brokers",
            &args.brokers,
            "--prefix",
            &prefix,
            "--registry",
            &args.registry,
        ]),
        indexer: words(&[
            "--poll-ms",
            "20",
            "evm",
            "--rpc",
            &args.evm_rpc,
            "--escrow",
            &escrow,
            "--contracts",
            &registry,
            "--start",
            "1",
            "--range",
            "50",
        ]),
        chain,
        database_url,
        redis_url: args.redis_url.clone(),
        running: [None, None, None],
        kills: 0,
    };
    let traffic = Traffic {
        origin,
        user,
        solver,
        solver_key,
        committee,
        domain,
        open: vec![],
        claimed: vec![],
        nonce: 0,
        sent: 0,
    };
    Ok(Run {
        traffic,
        auditor,
        services,
        kafka,
        schema,
        audits: BTreeMap::new(),
    })
}

async fn phases(run: &mut Run, args: &Args) -> Res<Value> {
    // The services start on a chain that already has history.
    for _ in 0..60 {
        run.traffic.block().await?;
    }
    for service in ALL {
        run.services.start(service)?;
    }
    run.audit("1 backfill").await?;
    let reorgs = run.reorgs_and_crashes(args.depth, args.repeat).await?;
    run.audit("2 reorgs and crashes").await?;
    let replay_identical = run.replay().await?;
    run.audit("3 replay").await?;
    let (bad, dead_letters) = run.bad_messages().await?;
    run.audit("4 bad messages").await?;
    // One message and its transaction marker.
    let resumed = run.resume().await? <= 2;
    let gaps_noticed = run.lost_messages().await?;
    run.audit("5 lost messages").await?;
    run.second_indexer().await?;
    run.audit("6 second indexer").await?;
    let rebuild_identical = run.rebuild().await?;
    run.audit("7 rebuild from the chain").await?;
    let latency = run.latency(args.latency_blocks).await?;
    run.audit("8 latency").await?;
    let load = if args.load_events > 0 {
        load(run, args).await?
    } else {
        Value::Null
    };
    let clean = run
        .audits
        .values()
        .all(|a| a.differences == Differences::default());
    let passed = clean
        && replay_identical
        && resumed
        && rebuild_identical
        && i64::try_from(bad)? == dead_letters
        && gaps_noticed == 2;
    Ok(json!({
        "passed": passed,
        "chain": "Anvil, real contract events",
        "transactions": run.traffic.sent,
        "reorgs": reorgs,
        "deepestReorg": args.depth,
        "serviceKills": run.services.kills,
        "audits": run.audits,
        "indexerResumedWhereItStopped": resumed,
        "replayIdentical": replay_identical,
        "rebuildIdentical": rebuild_identical,
        "badMessages": bad,
        "deadLetters": dead_letters,
        "sinksThatNoticedLostMessages": gaps_noticed,
        "latency": latency,
        "load": load,
    }))
}

#[tokio::main]
async fn main() -> Res<()> {
    let args = Args::parse();
    hm_telemetry::init(None)?;
    std::fs::create_dir_all(&args.logs)?;
    let run_id = hm_e2e::unix_now();
    let admin = PgPoolOptions::new()
        .max_connections(1)
        .connect(&args.database_url)
        .await?;
    // Only digits are put into the statement.
    let database = format!("hm_pipeline_e2e_{run_id}");
    sqlx::query(sqlx::AssertSqlSafe(format!("CREATE DATABASE {database}")))
        .execute(&admin)
        .await?;
    let (server, _) = args
        .database_url
        .rsplit_once('/')
        .ok_or("DATABASE_URL has no database")?;
    let url = format!("{server}/{database}");
    let pool = PgPoolOptions::new()
        .max_connections(4)
        .connect(&url)
        .await?;
    sqlx::migrate!("../migrations").run(&pool).await?;

    let mut run = setup(&args, run_id, pool.clone(), url).await?;
    let result = phases(&mut run, &args).await;

    // Everything this run created goes away again.
    for child in run.services.running.iter_mut().flatten() {
        child.kill().await?;
    }
    run.auditor.clear_redis().await?;
    run.kafka.delete_topic(&run.auditor.chain).await?;
    pool.close().await;
    sqlx::query(sqlx::AssertSqlSafe(format!(
        "DROP DATABASE {database} WITH (FORCE)"
    )))
    .execute(&admin)
    .await?;

    let report = result?;
    println!("{}", serde_json::to_string_pretty(&report)?);
    if report["passed"] == true {
        Ok(())
    } else {
        Err(Error::from("the pipeline differs from the chain"))
    }
}
