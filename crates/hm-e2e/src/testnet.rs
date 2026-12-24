//! Deploys to Sepolia and Sui testnet, and measures intents settled across public testnets.
//!
//! The Solana fill program is deployed by `scripts/testnet.sh`. Keys come from the environment
//! (`HM_TESTNET_*_KEY`) and from key files. All tokens are test tokens without value.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use alloy::network::TransactionBuilder;
use alloy::primitives::{Address, B256, Bytes, U256, keccak256};
use alloy::providers::Provider;
use alloy::rpc::types::TransactionRequest;
use alloy::signers::local::PrivateKeySigner;
use base64::Engine;
use clap::{Parser, Subcommand};
use hm_attester::Attester;
use hm_chains::cli::key_from_env;
use hm_chains::evm::{Escrow, IntentBook, connect, send};
use hm_chains::solana::{SolanaFiller, SolanaReader, SolanaRpc};
use hm_chains::sui::{SuiFiller, SuiReader, token_id};
use hm_chains::{Destination, Filler};
use hm_e2e::deploy;
use hm_e2e::{Res, latencies, unix_now};
use hm_relayer::Relayer;
use hm_solver::{Behaviour, Policy, Quote, Solver};
use hm_types::{Order, Status, domains};
use serde::{Deserialize, Serialize};
use solana_keypair::{Keypair, read_keypair_file};
use sui_crypto::ed25519::Ed25519PrivateKey;
use sui_sdk_types::StructTag;

const INPUT: u64 = 1_000_000;
const OUTPUT: u64 = 990_000;
const WINDOW: u64 = 3 * 3_600;
/// Public RPCs limit requests.
const POLL: Duration = Duration::from_secs(5);
/// Origin blocks before the solver pays, so that a short reorg can't remove its claim.
const CONFIRMATIONS: u64 = 2;

#[derive(Debug, Parser)]
#[command(about)]
struct Args {
    #[arg(
        long,
        env = "SEPOLIA_RPC_URL",
        default_value = "https://ethereum-sepolia-rpc.publicnode.com",
        hide_env_values = true
    )]
    evm_rpc: String,
    #[arg(
        long,
        env = "SOLANA_DEVNET_RPC_URL",
        default_value = "https://api.devnet.solana.com",
        hide_env_values = true
    )]
    solana_rpc: String,
    #[arg(
        long,
        env = "SUI_TESTNET_RPC_URL",
        default_value = "https://fullnode.testnet.sui.io:443",
        hide_env_values = true
    )]
    sui_rpc: String,
    /// Solana key file.
    #[arg(long)]
    solana_key: PathBuf,
    /// Sui key file, as written by `sui keytool generate ed25519`.
    #[arg(long)]
    sui_key: PathBuf,
    /// Public addresses of the deployment.
    #[arg(long, default_value = "deployments/testnet.json")]
    deployment: PathBuf,
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Deploy the contracts and write the deployment file. Refuses to overwrite one.
    Deploy {
        /// `intent_filler` on Solana devnet.
        #[arg(long)]
        solana_program: String,
        #[arg(long, default_value = "contracts/evm/out")]
        evm_out: PathBuf,
        #[arg(long, default_value = "contracts/sui/build/hypermesh/bytecode_modules")]
        sui_modules: PathBuf,
    },
    /// Settle intents and report how long they took.
    Run {
        /// Intents per destination.
        #[arg(long, default_value_t = 10)]
        intents: usize,
        /// Seconds to wait for all of them.
        #[arg(long, default_value_t = 1_800)]
        timeout: u64,
    },
}

/// Everything here is public.
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Deployment {
    chain_id: u64,
    deploy_block: u64,
    escrow: Address,
    registry: Address,
    verifier: Address,
    input_token: Address,
    stake_token: Address,
    attesters: Vec<Address>,
    solana_program: String,
    solana_mint: String,
    sui_package: String,
    sui_filler: String,
}

struct Keys {
    deployer: PrivateKeySigner,
    user: PrivateKeySigner,
    solver: PrivateKeySigner,
    relayer: PrivateKeySigner,
    attesters: Vec<PrivateKeySigner>,
    solana: Keypair,
    sui: Ed25519PrivateKey,
}

/// `base64(0x00 || seed)`, where 0 stands for ed25519.
fn sui_key(path: &Path) -> Res<Ed25519PrivateKey> {
    let text = std::fs::read_to_string(path)?;
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(text.trim())
        .map_err(|_| "the Sui key file is not base64")?;
    match bytes.split_first() {
        Some((0, seed)) => Ok(Ed25519PrivateKey::new(
            seed.try_into().map_err(|_| "wrong Sui key length")?,
        )),
        _ => Err("not an ed25519 Sui key".into()),
    }
}

fn keys(args: &Args) -> Res<Keys> {
    let key = |name: &str| key_from_env(&format!("HM_TESTNET_{name}_KEY"));
    Ok(Keys {
        deployer: key("DEPLOYER")?,
        user: key("USER")?,
        solver: key("SOLVER")?,
        relayer: key("RELAYER")?,
        attesters: vec![key("ATTESTER_1")?, key("ATTESTER_2")?, key("ATTESTER_3")?],
        solana: read_keypair_file(&args.solana_key).map_err(|e| format!("Solana key: {e}"))?,
        sui: sui_key(&args.sui_key)?,
    })
}

fn solana_reader(args: &Args, program: &str) -> Res<SolanaReader> {
    Ok(SolanaReader {
        rpc: SolanaRpc::new(&args.solana_rpc),
        program: program.parse()?,
    })
}

async fn run_deploy(
    args: &Args,
    keys: &Keys,
    solana_program: &str,
    evm_out: &Path,
    sui_modules: &Path,
) -> Res<()> {
    if args.deployment.exists() {
        return Err(format!("{} exists already", args.deployment.display()).into());
    }
    // The chains that can fail for lack of coins go first.
    let reader = solana_reader(args, solana_program)?;
    let mint = deploy::solana_mint(&reader, &keys.solana).await?;
    let sui = deploy::sui(&args.sui_rpc, sui_modules, &keys.sui).await?;
    tracing::info!(package = %sui.package, "Sui package published");

    let provider = connect(&args.evm_rpc, keys.deployer.clone()).await?;
    let balance = provider.get_balance(keys.deployer.address()).await?;
    let deploy_block = provider.get_block_number().await?;
    // Gas for the other accounts. Attesters send no transactions.
    for account in [&keys.user, &keys.solver, &keys.relayer] {
        let tx = TransactionRequest::default()
            .with_to(account.address())
            .with_value(balance / U256::from(6));
        provider.send_transaction(tx).await?.get_receipt().await?;
    }
    let attesters: Vec<Address> = keys
        .attesters
        .iter()
        .map(PrivateKeySigner::address)
        .collect();
    let domains = [domains::SOLANA_DEVNET, domains::SUI_TESTNET];
    let deployer = keys.deployer.clone();
    let origin = deploy::origin(&args.evm_rpc, deployer, evm_out, &attesters, &domains).await?;
    origin.register_solver(keys.solver.clone(), 1_000).await?;

    let deployment = Deployment {
        chain_id: origin.escrow.origin.chain_id,
        deploy_block,
        escrow: origin.escrow.origin.escrow,
        registry: origin.registry,
        verifier: origin.escrow.origin.verifier,
        input_token: origin.token,
        stake_token: origin.stake,
        attesters,
        solana_program: solana_program.to_owned(),
        solana_mint: mint.to_string(),
        sui_package: sui.package.to_string(),
        sui_filler: sui.filler.to_string(),
    };
    if let Some(parent) = args.deployment.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let text = serde_json::to_string_pretty(&deployment)?;
    std::fs::write(&args.deployment, format!("{text}\n"))?;
    println!("{text}");
    Ok(())
}

async fn run_intents(args: &Args, keys: &Keys, intents: usize, timeout: u64) -> Res<()> {
    let text = std::fs::read_to_string(&args.deployment)?;
    let deployment: Deployment = serde_json::from_str(&text)?;
    let connect_as = async |key: &PrivateKeySigner| -> Res<Escrow> {
        let provider = connect(&args.evm_rpc, key.clone()).await?;
        if provider.get_chain_id().await? != deployment.chain_id {
            return Err("the RPC serves another chain than the deployment".into());
        }
        Ok(Escrow::load(provider, deployment.escrow).await?)
    };
    let user = connect_as(&keys.user).await?;

    let solana = solana_reader(args, &deployment.solana_program)?;
    let mint: solana_pubkey::Pubkey = deployment.solana_mint.parse()?;
    let mint = B256::from(mint.to_bytes());
    let sui = SuiReader::new(
        &args.sui_rpc,
        deployment.sui_package.parse()?,
        deployment.sui_filler.parse()?,
    )?;
    let tokens = [
        (domains::SOLANA_DEVNET, mint),
        (domains::SUI_TESTNET, token_id(&StructTag::sui())),
    ];

    // Three attesters behind HTTP, as in production, but in one process.
    let mut urls = Vec::new();
    for key in &keys.attesters {
        let readers = BTreeMap::from([
            (domains::SOLANA_DEVNET, Destination::Solana(solana.clone())),
            (domains::SUI_TESTNET, Destination::Sui(sui.clone())),
        ]);
        let attester = Arc::new(Attester::new(key.clone(), user.origin, readers));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        urls.push(format!("http://{}", listener.local_addr()?));
        let router = hm_attester::router(attester);
        tokio::spawn(async move { axum::serve(listener, router).await });
    }
    let book = |confirmations| IntentBook::new(deployment.deploy_block, confirmations);
    let relayer = Relayer::new(connect_as(&keys.relayer).await?, book(0), urls);
    tokio::spawn(async move { relayer.run(POLL).await });

    let quote = |(_, token): &(u64, B256)| Quote {
        input_token: deployment.input_token,
        output_token: *token,
        numerator: 99,
        denominator: 100,
    };
    let policy = Policy {
        quotes: tokens.iter().map(quote).collect(),
        min_time_to_claim: Duration::from_secs(1_800),
        min_time_to_fill: Duration::from_secs(600),
        behaviour: Behaviour::Honest,
    };
    let solana_filler = SolanaFiller {
        reader: solana,
        keypair: keys.solana.insecure_clone(),
        mint,
    };
    let fillers = BTreeMap::from([
        (domains::SOLANA_DEVNET, Filler::Solana(solana_filler)),
        (
            domains::SUI_TESTNET,
            Filler::Sui(SuiFiller::new(
                sui,
                keys.sui.clone(),
                vec![StructTag::sui()],
            )),
        ),
    ]);
    let escrow = connect_as(&keys.solver).await?;
    let mut solver = Solver::new(
        escrow,
        book(CONFIRMATIONS),
        keys.solver.clone(),
        fillers,
        policy,
    );
    tokio::spawn(async move { solver.run(POLL).await });

    // One intent per destination at a time, so that each latency is that of a single intent.
    let token = hm_types::Erc20::new(deployment.input_token, user.contract.provider().clone());
    let total = U256::from(INPUT) * U256::from(intents * tokens.len());
    send(token.mint(keys.user.address(), total)).await?;
    send(token.approve(deployment.escrow, total)).await?;
    let mut mine = Vec::new();
    let mut view = book(0);
    let deadline = Instant::now() + Duration::from_secs(timeout);
    for round in 0..intents {
        let first = mine.len();
        for (domain, token) in tokens {
            let now = user.head().await?.1.max(unix_now());
            let order = Order {
                user: keys.user.address(),
                inputToken: deployment.input_token,
                inputAmount: U256::from(INPUT),
                destinationDomain: domain,
                outputToken: token,
                minOutputAmount: OUTPUT,
                recipient: keccak256(PrivateKeySigner::random().to_bytes()),
                exclusiveSolver: Address::ZERO,
                nonce: B256::from(PrivateKeySigner::random().to_bytes()).into(),
                openDeadline: now + WINDOW,
                fillDeadline: now + WINDOW,
            };
            mine.push(user.origin.intent_id(&order));
            send(user.contract.open(order, Bytes::new())).await?;
        }
        loop {
            // A public RPC can fail now and then; the next pass reads again.
            if let Err(error) = view.sync(&user).await {
                tracing::warn!(%error, "sync failed");
            }
            let settled = |id: &B256| {
                let intent = view.intents.get(id);
                intent.is_some_and(|i| i.status == Status::Settled)
            };
            if mine[first..].iter().all(settled) {
                break;
            }
            if Instant::now() > deadline {
                return Err(format!("timed out in round {round}").into());
            }
            tokio::time::sleep(POLL).await;
        }
        tracing::info!(round, "settled");
    }

    view.intents.retain(|id, _| mine.contains(id));
    let latency = latencies(&user, &view).await?;
    let settled: Vec<_> = view
        .intents
        .iter()
        .map(|(id, i)| {
            serde_json::json!({
                "intent": id, "domain": i.order.destinationDomain, "openTx": i.open_tx,
                "settleTx": i.last_tx, "fill": i.destination_tx_ref,
            })
        })
        .collect();
    let report = serde_json::json!({
        "environment": if deployment.chain_id == 31337 { "local rehearsal" } else { "public testnets" },
        "settled": settled.len(),
        "openToSettledSecondsP50P95": latency,
        "intents": settled,
    });
    println!("{}", serde_json::to_string_pretty(&report)?);
    Ok(())
}

#[tokio::main]
async fn main() -> Res<()> {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .with_writer(std::io::stderr)
        .init();
    let args = Args::parse();
    let keys = keys(&args)?;
    match &args.command {
        Command::Deploy {
            solana_program,
            evm_out,
            sui_modules,
        } => run_deploy(&args, &keys, solana_program, evm_out, sui_modules).await,
        Command::Run { intents, timeout } => run_intents(&args, &keys, *intents, *timeout).await,
    }
}
