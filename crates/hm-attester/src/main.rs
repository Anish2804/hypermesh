//! Attester service. The signing key is read from `HM_ATTESTER_KEY`.

use std::net::SocketAddr;
use std::sync::Arc;

use alloy::primitives::Address;
use clap::Parser;
use hm_attester::{Attester, router};
use hm_chains::cli::{DestinationArgs, key_from_env};
use hm_types::Origin;

#[derive(Debug, Parser)]
#[command(about)]
struct Args {
    /// Address to serve on. Attesters are reached through the relayer, not from the internet.
    #[arg(long, env = "HM_ATTESTER_LISTEN", default_value = "127.0.0.1:18101")]
    listen: SocketAddr,
    /// Origin chain id.
    #[arg(long, env = "HM_ORIGIN_CHAIN_ID", default_value_t = 31337)]
    chain_id: u64,
    /// `IntentEscrow` address.
    #[arg(long, env = "HM_ESCROW")]
    escrow: Address,
    /// `SettlementVerifier` address.
    #[arg(long, env = "HM_VERIFIER")]
    verifier: Address,
    #[command(flatten)]
    destinations: DestinationArgs,
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::from_default_env())
        .init();
    let args = Args::parse();
    let key = key_from_env("HM_ATTESTER_KEY")?;
    let origin = Origin {
        chain_id: args.chain_id,
        escrow: args.escrow,
        verifier: args.verifier,
    };
    tracing::info!(signer = %key.address(), listen = %args.listen, "attester starting");
    let attester = Attester::new(key, origin, args.destinations.readers()?);
    let listener = tokio::net::TcpListener::bind(args.listen).await?;
    axum::serve(listener, router(Arc::new(attester))).await?;
    Ok(())
}
