//! Runs the searcher on a local fork of mainnet state (scripts/searcher.sh). SIMULATED: nothing here
//! can reach mainnet.
//!
//! 1. Real: takes the price gaps that the forked block left behind.
//! 2. Induced (ADR-0015): a test account moves the price with its own funds, and once that trade is
//!    in a block, the searcher takes the gap.
//! 3. A deep reorg undoes trades of both. A second one undoes only the searcher's last trades, which
//!    it has to make again.
//!
//! At the end the profits must match the owner's balance, and TimescaleDB must hold exactly the
//! events of the chain.

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::process::Stdio;
use std::time::Duration;

use alloy::eips::BlockNumberOrTag;
use alloy::network::EthereumWallet;
use alloy::primitives::{Address, B256, Bytes, U256, address, uint};
use alloy::providers::ext::AnvilApi;
use alloy::providers::{DynProvider, Provider, ProviderBuilder, WsConnect};
use alloy::pubsub::Subscription;
use alloy::rpc::types::anvil::ReorgOptions;
use alloy::rpc::types::{Filter, Header};
use alloy::signers::local::PrivateKeySigner;
use alloy::sol_types::{SolEvent, SolValue};
use clap::Parser;
use hm_executor::{Executor, Gas, abi};
use hm_ingest::Loader;
use hm_risk::{Limits, Risk};
use hm_searcher::{Outcome, Pair, Searcher, Settled, Target, Version};
use hm_strategies::arbitrage::Search;
use hm_stream::kafka::Kafka;
use serde_json::json;
use sqlx::{Executor as _, PgPool, Row};
use tokio::process::{Child, Command};
use tokio::time::timeout;

type Res<T> = Result<T, Box<dyn std::error::Error>>;

const USDC: Address = address!("0xA0b86991c6218b36c1d19D4a2e9Eb0cE3606eB48");
const WETH: Address = address!("0xC02aaA39b223FE8D0A0e5C4F27eAD9083C756Cc2");
const POOL_MANAGER: Address = address!("0x000000000004444c5dc75cB358380D2e3dE08A90");
const V2_PAIR: Address = address!("0xB4e16d0168e52d35CaCD2c6185b44281Ec28C9Dc");
/// All Uniswap WETH/USDC pools of the factories (scripts/record-pool-code.py).
const POOLS: [(Address, Version); 5] = [
    (V2_PAIR, Version::V2),
    (
        address!("0xE0554a476A092703abdB3Ef35c80e0D76d32939F"),
        Version::V3,
    ),
    (
        address!("0x88e6A0c2dDD26FEEb64F039a2c41296FcB3f5640"),
        Version::V3,
    ),
    (
        address!("0x8ad599c3A0ff1De082011EFDDc58f1908eb6e6D8"),
        Version::V3,
    ),
    (
        address!("0x7BeA39867e4169DBe237d55C8242a8f2fcDcc387"),
        Version::V3,
    ),
];
const ETHER: U256 = uint!(1_000_000_000_000_000_000_U256);
const CHAIN: &str = "evm-31337";
const HEAD_TIMEOUT: Duration = Duration::from_secs(60);

alloy::sol! {
    #[sol(rpc)]
    interface Token {
        function balanceOf(address owner) external view returns (uint256);
        function transfer(address to, uint256 amount) external returns (bool);
        function deposit() external payable;
    }
    #[sol(rpc)]
    interface PairV2 {
        function getReserves() external view returns (uint112 reserve0, uint112 reserve1, uint32 time);
        function swap(uint256 amount0Out, uint256 amount1Out, address to, bytes data) external;
    }
}

#[derive(Debug, Parser)]
struct Args {
    /// WebSocket URL of an Anvil node with mainnet state and chain id 31337.
    #[arg(long)]
    ws: String,
    /// Foundry's output directory.
    #[arg(long, default_value = "contracts/evm/out")]
    artifacts: PathBuf,
    /// Induced price gaps.
    #[arg(long, default_value_t = 40)]
    rounds: u32,
    /// Blocks taken back by the reorg.
    #[arg(long, default_value_t = 12)]
    reorg: u64,
    /// Directory with `hm-indexer` and `hm-sink`. Without it the pipeline isn't checked.
    #[arg(long, requires = "database_url")]
    binaries: Option<PathBuf>,
    /// Postgres server. The run creates and drops its own database there.
    #[arg(long, env = "DATABASE_URL", hide_env_values = true)]
    database_url: Option<String>,
    /// Directory for the logs of the services.
    #[arg(long, default_value = ".local/searcher")]
    logs: PathBuf,
}

/// The searcher together with the blocks it reacts to.
struct Run {
    provider: DynProvider,
    heads: Subscription<Header>,
    searcher: Searcher,
    settled: Vec<Settled>,
    refused: Vec<String>,
    /// Last block handled, and whether it led to nothing.
    at: B256,
    quiet: bool,
}

impl Run {
    /// Hands `head` to the searcher.
    async fn handle(&mut self, head: &Header) -> Res<()> {
        let (settled, outcome) = self.searcher.on_block(head).await?;
        self.settled.extend(settled);
        self.quiet = !matches!(outcome, Outcome::Sent(_) | Outcome::Waiting);
        match outcome {
            Outcome::Refused(o, why) => {
                self.refused.push(format!("{} USDC units: {why}", o.profit))
            }
            Outcome::Rejected(o) => {
                return Err(format!("the simulation disagrees with the pool math: {o:?}").into());
            }
            _ => {}
        }
        self.at = head.hash;
        Ok(())
    }

    /// Hands over new blocks until the searcher has seen the last one and has nothing left to do.
    /// Returns how many trades settled.
    async fn until_quiet(&mut self) -> Res<usize> {
        let before = self.settled.len();
        while !self.quiet || head(&self.provider).await?.hash != self.at {
            let next = timeout(HEAD_TIMEOUT, self.heads.recv()).await??;
            self.handle(&next).await?;
        }
        Ok(self.settled.len() - before)
    }
}

async fn head(provider: &DynProvider) -> Res<Header> {
    let block = provider
        .get_block_by_number(BlockNumberOrTag::Latest)
        .await?;
    Ok(block.ok_or("no head")?.header)
}

async fn deploy_router(
    provider: &DynProvider,
    executor: &mut Executor,
    args: &Args,
) -> Res<Address> {
    let text = std::fs::read(
        args.artifacts
            .join("FlashArbRouter.sol/FlashArbRouter.json"),
    )?;
    let json: serde_json::Value = serde_json::from_slice(&text)?;
    let code: Bytes = json["bytecode"]["object"]
        .as_str()
        .ok_or("no bytecode")?
        .parse()?;
    let init = [
        code.to_vec(),
        (executor.owner, POOL_MANAGER, WETH).abi_encode_params(),
    ]
    .concat();
    let gas = Gas {
        limit: 5_000_000,
        max_fee: provider.get_gas_price().await? * 2,
        tip: 0,
    };
    let bundle = executor.bundle(None, init.into(), gas).await?;
    let hash = executor.send(&bundle).await?[0];
    // On a live fork the first block can take a while.
    for _ in 0..1_200 {
        if let Some(receipt) = executor.receipt(hash).await? {
            let address = receipt.contract_address.filter(|_| receipt.status());
            return address.ok_or_else(|| "the router was not deployed".into());
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    Err("no receipt for the router".into())
}

/// The test account sells `amount` of WETH or USDC on the v2 pair and takes the loss itself. Returns
/// the block of the swap.
async fn move_price(
    user: &DynProvider,
    account: Address,
    sell_weth: bool,
    amount: U256,
) -> Res<u64> {
    let token = Token::new(if sell_weth { WETH } else { USDC }, user);
    let pair = PairV2::new(V2_PAIR, user);
    let reserves = pair.getReserves().call().await?;
    let (reserve0, reserve1) = (U256::from(reserves.reserve0), U256::from(reserves.reserve1));
    let (r_in, r_out) = if sell_weth {
        (reserve1, reserve0)
    } else {
        (reserve0, reserve1)
    };
    let out = hm_evm_sim::v2::amount_out(amount, r_in, r_out).ok_or("no quote")?;
    let (out0, out1) = if sell_weth {
        (out, U256::ZERO)
    } else {
        (U256::ZERO, out)
    };
    let paid = token
        .transfer(V2_PAIR, amount)
        .send()
        .await?
        .get_receipt()
        .await?;
    let swap = pair.swap(out0, out1, account, Bytes::new());
    let swapped = swap.send().await?.get_receipt().await?;
    if !(paid.status() && swapped.status()) {
        return Err("the test account's trade failed".into());
    }
    Ok(swapped.block_number.ok_or("no block")?)
}

/// The indexer and the TimescaleDB sink, with their own topics and database.
struct Pipeline {
    admin: PgPool,
    pool: PgPool,
    database: String,
    services: Vec<Child>,
}

impl Pipeline {
    async fn start(args: &Args, router: Address, start: u64) -> Res<Option<Self>> {
        let (Some(binaries), Some(server)) = (&args.binaries, &args.database_url) else {
            return Ok(None);
        };
        let admin = PgPool::connect(server).await?;
        let id = format!("hm_searcher_{}", std::process::id());
        // Built from digits only.
        admin
            .execute(sqlx::AssertSqlSafe(format!("CREATE DATABASE {id}")))
            .await?;
        let base = server
            .rsplit_once('/')
            .ok_or("DATABASE_URL has no database")?
            .0;
        let url = format!("{base}/{id}");
        std::fs::create_dir_all(&args.logs)?;
        let spawn = |binary: &str, options: &[&str]| -> Res<Child> {
            let log = std::fs::File::create(args.logs.join(format!("{binary}.log")))?;
            Ok(Command::new(binaries.join(binary))
                .args(["--prefix", &id])
                .args(options)
                .env("DATABASE_URL", &url)
                .stdout(Stdio::null())
                .stderr(log)
                .kill_on_drop(true)
                .spawn()?)
        };
        let http = args.ws.replacen("ws://", "http://", 1);
        let pools: Vec<_> = POOLS.iter().map(|(a, _)| a.to_string()).collect();
        let indexer = spawn(
            "hm-indexer",
            &[
                "--poll-ms",
                "20",
                "evm",
                "--rpc",
                &http,
                "--escrow",
                &router.to_string(),
                "--contracts",
                &pools.join(","),
                "--start",
                &start.to_string(),
            ],
        )?;
        let sink = spawn("hm-sink", &["--chains", CHAIN, "timescale"])?;
        Ok(Some(Self {
            admin,
            pool: PgPool::connect(&url).await?,
            database: id,
            services: vec![indexer, sink],
        }))
    }

    /// Waits until the database has the head, then returns the number of missing and extra events.
    async fn compare(&self, provider: &DynProvider, filter: &Filter) -> Res<(usize, usize, usize)> {
        let target = head(provider).await?;
        let mut tries = 0;
        loop {
            let tip: Result<Option<Vec<u8>>, _> =
                sqlx::query_scalar("SELECT hash FROM chain_blocks ORDER BY number DESC LIMIT 1")
                    .fetch_optional(&self.pool)
                    .await;
            if matches!(&tip, Ok(Some(hash)) if *hash == target.hash.to_vec()) {
                break;
            }
            tries += 1;
            if tries > 600 {
                return Err(
                    format!("the sink did not reach block {}: {tip:?}", target.number).into(),
                );
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        let rows = sqlx::query("SELECT block_number, event_index, tx, emitter FROM chain_events")
            .fetch_all(&self.pool)
            .await?;
        let mut stored = BTreeSet::new();
        for row in &rows {
            let (block, index): (i64, i32) = (row.try_get(0)?, row.try_get(1)?);
            let (tx, emitter): (Vec<u8>, Vec<u8>) = (row.try_get(2)?, row.try_get(3)?);
            stored.insert((block.unsigned_abs(), index.unsigned_abs(), tx, emitter));
        }
        let mut expected = BTreeSet::new();
        for log in provider.get_logs(filter).await? {
            let index = u32::try_from(log.log_index.ok_or("no index")?)?;
            let tx = log.transaction_hash.ok_or("no transaction")?.to_vec();
            let emitter = log.address().to_vec();
            expected.insert((log.block_number.ok_or("no block")?, index, tx, emitter));
        }
        let missing = expected.difference(&stored).count();
        let extra = stored.difference(&expected).count() + rows.len() - stored.len();
        Ok((expected.len(), missing, extra))
    }

    /// Stops the services and removes the topic and the database of this run.
    async fn remove(mut self) -> Res<()> {
        for service in &mut self.services {
            service.kill().await?;
        }
        let kafka = Kafka {
            brokers: std::env::var("KAFKA_BROKERS").unwrap_or("127.0.0.1:18092".into()),
            prefix: self.database.clone(),
        };
        kafka.delete_topic(CHAIN).await?;
        self.pool.close().await;
        let drop = format!("DROP DATABASE {} WITH (FORCE)", self.database);
        self.admin.execute(sqlx::AssertSqlSafe(drop)).await?;
        Ok(())
    }
}

fn percentile(mut values: Vec<Duration>, percent: usize) -> u128 {
    values.sort_unstable();
    let last = values.len().saturating_sub(1);
    values
        .get(last * percent / 100)
        .map_or(0, Duration::as_micros)
}

#[tokio::main]
async fn main() -> Res<()> {
    let args = Args::parse();
    hm_telemetry::init(None)?;
    let mut pipeline = None;
    let result = run(&args, &mut pipeline).await;
    if let Some(pipeline) = pipeline {
        pipeline.remove().await?;
    }
    let report = result?;
    println!("{}", serde_json::to_string_pretty(&report)?);
    if report["passed"] == true {
        Ok(())
    } else {
        Err("the run failed; see the report".into())
    }
}

async fn run(args: &Args, pipeline: &mut Option<Pipeline>) -> Res<serde_json::Value> {
    let connect = |key: &PrivateKeySigner| {
        ProviderBuilder::new()
            .with_simple_nonce_management()
            .wallet(EthereumWallet::from(key.clone()))
            .connect_ws(WsConnect::new(&args.ws))
    };
    // Random keys that exist only in this process, funded by the local node.
    let (key, test_key) = (PrivateKeySigner::random(), PrivateKeySigner::random());
    let (owner, test_account) = (key.address(), test_key.address());
    let provider = hm_ingest::connect(&args.ws).await?;
    let user = connect(&test_key).await?.erased();
    let mut executor = Executor::new(provider.clone(), key).await?;
    provider
        .anvil_set_balance(owner, ETHER * U256::from(100))
        .await?;
    provider
        .anvil_set_balance(test_account, ETHER * U256::from(20_000))
        .await?;

    let forked = head(&provider).await?;
    let router = deploy_router(&provider, &mut executor, args).await?;
    *pipeline = Pipeline::start(args, router, forked.number + 1).await?;
    let mut heads = provider.subscribe_blocks().await?;
    let start = head(&provider).await?;
    let target = Target {
        pair: Pair {
            token0: USDC,
            token1: WETH,
            weth: WETH,
            pools: POOLS.to_vec(),
        },
        router,
        search: Search {
            base_is_token0: true,
            min_input: uint!(1_000_000_U256),
            max_input: uint!(10_000_000_000_000_U256),
            min_profit: uint!(1_000_000_U256),
        },
    };
    let risk = Risk::new(Limits {
        max_input: target.search.max_input,
        min_net_profit: uint!(1_000_000_U256),
        max_base_fee: 100_000_000_000,
        max_loss: uint!(100_000_000_U256),
        max_failures: 3,
        kill_file: Some(args.logs.join("STOP")),
    });
    let loader = Loader::new(provider.clone(), &args.artifacts)?;
    let searcher = Searcher::new(
        provider.clone(),
        loader.clone(),
        target,
        executor,
        risk,
        &start,
    )
    .await?;
    while heads.try_recv().is_ok() {} // Older than `start`.
    let mut run = Run {
        provider: provider.clone(),
        heads,
        searcher,
        settled: vec![],
        refused: vec![],
        at: B256::ZERO,
        quiet: false,
    };

    run.handle(&start).await?;
    let real = run.until_quiet().await?;
    if real == 0 {
        return Err("the forked block has no opportunity".into());
    }

    let weth = Token::new(WETH, &user);
    weth.deposit()
        .value(ETHER * U256::from(10_000))
        .send()
        .await?
        .get_receipt()
        .await?;
    run.until_quiet().await?;
    let mut induced = 0;
    for round in 0..args.rounds {
        // Sizes from 10 to 95 WETH, there and back.
        let sell_weth = round % 2 == 0;
        let size = ETHER * U256::from(10 + round / 2 * 17 % 90);
        let amount = if sell_weth {
            size
        } else {
            Token::new(USDC, &user)
                .balanceOf(test_account)
                .call()
                .await?
        };
        move_price(&user, test_account, sell_weth, amount).await?;
        induced += run.until_quiet().await?;
    }

    let filter = Filter::new()
        .address(
            POOLS
                .iter()
                .map(|(a, _)| *a)
                .chain([router])
                .collect::<Vec<_>>(),
        )
        .from_block(forked.number + 1);
    let trades = |logs: Vec<alloy::rpc::types::Log>| -> Vec<U256> {
        let executed = logs.iter().filter(|l| l.address() == router);
        executed
            .filter_map(|l| abi::Executed::decode_log(&l.inner).ok().map(|e| e.profit))
            .collect()
    };
    let count = async || Res::Ok(trades(provider.get_logs(&filter).await?).len());
    let reorg = async |depth: u64| -> Res<usize> {
        let before = count().await?;
        let options = ReorgOptions {
            depth,
            tx_block_pairs: vec![],
        };
        provider.anvil_reorg(options).await?;
        let undone = before - count().await?;
        provider.evm_mine(None).await?;
        Ok(undone)
    };
    let mut undone = reorg(args.reorg).await?;
    run.until_quiet().await?;

    let moved_at = move_price(&user, test_account, true, ETHER * U256::from(50)).await?;
    let taken = run.until_quiet().await?;
    let only_ours = reorg(head(&provider).await?.number - moved_at).await?;
    undone += only_ours;
    let retaken = run.until_quiet().await?;
    let again = taken > 0 && only_ours == taken && retaken == taken;

    // The searcher's market against the node's.
    let last = head(&provider).await?;
    let mut fresh = vec![];
    for (address, version) in POOLS {
        let at = last.hash.into();
        let state = match version {
            Version::V2 => loader.v2(address, at).await?,
            Version::V3 => loader.v3(address, at).await?,
        };
        fresh.push((address, state));
    }
    let market_correct = run.searcher.market().pools() == fresh.as_slice();

    // What the chain says.
    let profits = trades(provider.get_logs(&filter).await?);
    let total: U256 = profits.iter().sum();
    let balance = Token::new(USDC, &provider).balanceOf(owner).call().await?;
    let exact = |s: &&Settled| s.profit == Some(s.trade.simulated);
    let failed = run.settled.iter().filter(|s| s.profit.is_none()).count();
    let as_simulated = run.settled.iter().filter(exact).count();
    let database = match pipeline {
        Some(p) => Some(p.compare(&provider, &filter).await?),
        None => None,
    };
    let clean = database.is_none_or(|(_, missing, extra)| missing + extra == 0);
    let passed = failed == 0
        && as_simulated == run.settled.len()
        && total == balance
        && undone > only_ours
        && again
        && market_correct
        && induced >= args.rounds as usize
        && clean;
    let time = |f: fn(&Settled) -> Duration| {
        let all: Vec<_> = run.settled.iter().map(f).collect();
        json!({"p50": percentile(all.clone(), 50), "p95": percentile(all, 95)})
    };
    let first: Vec<_> = run.settled[..real]
        .iter()
        .map(|s| {
            let o = s.trade.opportunity;
            json!({
                "foundAtBlock": s.trade.found_at, "buyPool": POOLS[o.buy].0, "sellPool": POOLS[o.sell].0,
                "borrowedUsdc": o.amount_in.to_string(), "profitUsdc": s.profit.map(|p| p.to_string()),
                "gasUsed": s.gas_used, "simulatedGas": s.trade.simulated_gas, "tx": s.trade.tx,
            })
        })
        .collect();
    Ok(json!({
        "label": "SIMULATED: local fork of mainnet state. Amounts in USDC base units (6 decimals), before gas.",
        "forkBlock": forked.number,
        "realOpportunities": first,
        "inducedTrades": induced,
        "tradesUndoneByReorg": undone,
        "tradesMadeAgain": format!("{retaken}/{only_ours}"),
        "marketEqualsNode": market_correct,
        "marketLoads": run.searcher.loads,
        "failedTrades": failed,
        "profitExactlyAsSimulated": format!("{as_simulated}/{}", run.settled.len()),
        "canonicalProfit": total.to_string(),
        "ownerBalance": balance.to_string(),
        "refusedByRisk": run.refused,
        "database": database.map(|(events, missing, extra)| json!({"events": events, "missing": missing, "extra": extra})),
        "microseconds": {
            "marketUpdated": time(|s| s.trade.timing.updated),
            "decided": time(|s| s.trade.timing.decided),
            "simulated": time(|s| s.trade.timing.simulated),
            "sent": time(|s| s.trade.timing.sent),
        },
        "passed": passed,
    }))
}
