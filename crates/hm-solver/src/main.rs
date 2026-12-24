//! Solver service. Keys: `HM_SOLVER_KEY` (origin), and per destination `HM_SOLANA_KEYPAIR` (path to
//! a keypair file) and `HM_SUI_KEY` (`suiprivkey…`).

use std::collections::BTreeMap;
use std::time::Duration;

use alloy::primitives::{Address, B256};
use clap::Parser;
use hm_chains::cli::{DestinationArgs, key_from_env};
use hm_chains::evm::{Escrow, IntentBook, connect};
use hm_chains::solana::SolanaFiller;
use hm_chains::sui::{SuiFiller, token_id};
use hm_chains::{ChainError, Filler};
use hm_solver::{Behaviour, Policy, Quote, Solver};

#[derive(Debug, Parser)]
#[command(about)]
struct Args {
    /// Origin RPC URL.
    #[arg(
        long,
        env = "HM_ORIGIN_RPC",
        default_value = "http://127.0.0.1:18545",
        hide_env_values = true
    )]
    origin_rpc: String,
    /// `IntentEscrow` address.
    #[arg(long, env = "HM_ESCROW")]
    escrow: Address,
    /// Block the escrow was deployed in.
    #[arg(long, env = "HM_DEPLOY_BLOCK", default_value_t = 0)]
    deploy_block: u64,
    /// Origin blocks a claim must be buried under before the solver pays on the destination.
    #[arg(long, env = "HM_CONFIRMATIONS", default_value_t = 0)]
    confirmations: u64,
    /// Origin token to accept.
    #[arg(long, env = "HM_INPUT_TOKEN")]
    input_token: Address,
    /// SPL mint to deliver on Solana.
    #[arg(long, env = "HM_SOLANA_MINT", requires = "solana_program")]
    solana_mint: Option<String>,
    /// Coin type to deliver on Sui.
    #[arg(long, env = "HM_SUI_COIN", requires = "sui_package")]
    sui_coin: Option<String>,
    /// Output units offered per `--denominator` input units.
    #[arg(long, env = "HM_NUMERATOR")]
    numerator: u64,
    /// See `--numerator`.
    #[arg(long, env = "HM_DENOMINATOR")]
    denominator: u64,
    /// Seconds an intent must have left to be claimed.
    #[arg(long, env = "HM_MIN_TIME_TO_CLAIM", default_value_t = 120)]
    min_time_to_claim: u64,
    /// Seconds an intent must have left to be filled.
    #[arg(long, env = "HM_MIN_TIME_TO_FILL", default_value_t = 45)]
    min_time_to_fill: u64,
    /// Test networks only: misbehave on purpose.
    #[arg(long, value_enum, default_value = "honest")]
    behaviour: Behaviour,
    /// Milliseconds between passes.
    #[arg(long, env = "HM_POLL_MS", default_value_t = 1000)]
    poll_ms: u64,
    #[command(flatten)]
    destinations: DestinationArgs,
}

fn config(message: impl Into<String>) -> ChainError {
    ChainError::Config(message.into())
}

fn env(name: &str) -> Result<String, ChainError> {
    std::env::var(name).map_err(|_| config(format!("{name} is not set")))
}

fn fillers(args: &Args) -> Result<(BTreeMap<u64, Filler>, Vec<B256>), ChainError> {
    let (mut fillers, mut tokens) = (BTreeMap::new(), Vec::new());
    if let (Some(reader), Some(mint)) = (args.destinations.solana()?, &args.solana_mint) {
        let keypair = solana_keypair::read_keypair_file(env("HM_SOLANA_KEYPAIR")?)
            .map_err(|_| config("HM_SOLANA_KEYPAIR is not a keypair file"))?;
        let mint: solana_pubkey::Pubkey = mint.parse().map_err(|_| config("invalid mint"))?;
        let mint = B256::from(mint.to_bytes());
        tokens.push(mint);
        let filler = SolanaFiller {
            reader,
            keypair,
            mint,
        };
        fillers.insert(args.destinations.solana_domain, Filler::Solana(filler));
    }
    if let (Some(reader), Some(coin)) = (args.destinations.sui()?, &args.sui_coin) {
        let key = sui_crypto::ed25519::Ed25519PrivateKey::from_suiprivkey(&env("HM_SUI_KEY")?)
            .map_err(|_| config("HM_SUI_KEY is not an ed25519 suiprivkey"))?;
        let coin: sui_sdk_types::StructTag = coin.parse().map_err(|_| config("invalid coin"))?;
        tokens.push(token_id(&coin));
        let filler = SuiFiller::new(reader, key, vec![coin]);
        fillers.insert(args.destinations.sui_domain, Filler::Sui(filler));
    }
    if fillers.is_empty() {
        return Err(config("no destination token configured"));
    }
    Ok((fillers, tokens))
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .init();
    let args = Args::parse();
    let (fillers, tokens) = fillers(&args)?;
    let quotes = tokens
        .into_iter()
        .map(|output_token| Quote {
            input_token: args.input_token,
            output_token,
            numerator: args.numerator,
            denominator: args.denominator,
        })
        .collect();
    let policy = Policy {
        quotes,
        min_time_to_claim: Duration::from_secs(args.min_time_to_claim),
        min_time_to_fill: Duration::from_secs(args.min_time_to_fill),
        behaviour: args.behaviour,
    };
    let key = key_from_env("HM_SOLVER_KEY")?;
    let provider = connect(&args.origin_rpc, key.clone()).await?;
    let escrow = Escrow::load(provider, args.escrow).await?;
    let book = IntentBook::new(args.deploy_block, args.confirmations);
    tracing::info!(solver = %key.address(), behaviour = ?args.behaviour, "solver starting");
    Solver::new(escrow, book, key, fillers, policy)
        .run(Duration::from_millis(args.poll_ms))
        .await;
    Ok(())
}
