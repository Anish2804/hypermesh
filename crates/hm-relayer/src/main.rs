//! Relayer service. The key that pays gas is read from `HM_RELAYER_KEY`; it has no special rights.

use std::net::SocketAddr;
use std::time::Duration;

use alloy::primitives::Address;
use clap::Parser;
use hm_chains::cli::key_from_env;
use hm_chains::evm::{Escrow, IntentBook, connect};
use hm_relayer::{Relayer, router};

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
    /// Origin blocks to wait before acting on an event.
    #[arg(long, env = "HM_CONFIRMATIONS", default_value_t = 0)]
    confirmations: u64,
    /// Attester base URLs, comma separated.
    #[arg(long, env = "HM_ATTESTERS", value_delimiter = ',', required = true)]
    attesters: Vec<String>,
    /// Address of the read-only API.
    #[arg(long, env = "HM_RELAYER_LISTEN", default_value = "127.0.0.1:18100")]
    listen: SocketAddr,
    /// Milliseconds between passes.
    #[arg(long, env = "HM_POLL_MS", default_value_t = 1000)]
    poll_ms: u64,
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .init();
    let args = Args::parse();
    let provider = connect(&args.origin_rpc, key_from_env("HM_RELAYER_KEY")?).await?;
    let escrow = Escrow::load(provider, args.escrow).await?;
    let book = IntentBook::new(args.deploy_block, args.confirmations);
    let origin = escrow.origin;
    let relayer = Relayer::new(escrow, book, args.attesters);
    let listener = tokio::net::TcpListener::bind(args.listen).await?;
    let api = axum::serve(listener, router(origin, relayer.book()));
    tokio::select! {
        result = api => result?,
        () = relayer.run(Duration::from_millis(args.poll_ms)) => {}
    }
    Ok(())
}
