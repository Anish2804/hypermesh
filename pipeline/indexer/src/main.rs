//! Runs the indexer for one chain. Read-only: it holds no keys.

use std::net::SocketAddr;
use std::time::Duration;

use alloy::primitives::Address;
use clap::{Parser, Subcommand};
use hm_chains::ChainError;
use hm_chains::solana::{SolanaReader, SolanaRpc};
use hm_indexer::evm::EvmSource;
use hm_indexer::solana::SolanaSource;
use hm_indexer::sui::SuiSource;
use hm_indexer::{Options, run};
use hm_stream::kafka::Kafka;
use hm_stream::registry::Registry;

/// Follows one chain and writes its events to Kafka.
#[derive(Debug, Parser)]
struct Args {
    /// Kafka bootstrap servers.
    #[arg(long, env = "KAFKA_BROKERS", default_value = "127.0.0.1:18092")]
    brokers: String,
    /// First part of the topic names.
    #[arg(long, env = "KAFKA_TOPIC_PREFIX", default_value = "hm")]
    prefix: String,
    /// Schema registry URL.
    #[arg(
        long,
        env = "SCHEMA_REGISTRY_URL",
        default_value = "http://127.0.0.1:18085"
    )]
    registry: String,
    /// Address to serve Prometheus metrics on.
    #[arg(long, env = "METRICS_ADDR")]
    metrics: Option<SocketAddr>,
    /// Pause between polls when there is nothing new, in milliseconds.
    #[arg(long, default_value_t = 500)]
    poll_ms: u64,
    /// Publish everything after this block again. Repairs sinks that lost messages. A number below
    /// the start block publishes the whole stream.
    #[arg(long)]
    rewind_to: Option<u64>,
    #[command(subcommand)]
    chain: Chain,
}

#[derive(Debug, Subcommand)]
enum Chain {
    /// An EVM chain.
    Evm {
        /// JSON-RPC URL.
        #[arg(long, env = "EVM_RPC_URL", hide_env_values = true)]
        rpc: String,
        /// `IntentEscrow` address.
        #[arg(long)]
        escrow: Address,
        /// More contracts, whose logs are kept as they are.
        #[arg(long, value_delimiter = ',')]
        contracts: Vec<Address>,
        /// First block.
        #[arg(long)]
        start: u64,
        /// Largest `eth_getLogs` range the node allows.
        #[arg(long, default_value_t = 2_000)]
        range: u64,
    },
    /// A Solana cluster.
    Solana {
        /// JSON-RPC URL.
        #[arg(long, env = "SOLANA_RPC_URL", hide_env_values = true)]
        rpc: String,
        /// `intent_filler` program id.
        #[arg(long)]
        program: String,
        /// HyperMesh domain id of the cluster.
        #[arg(long)]
        domain: u64,
        /// First slot.
        #[arg(long)]
        start: u64,
    },
    /// A Sui network.
    Sui {
        /// gRPC URL.
        #[arg(long, env = "SUI_RPC_URL", hide_env_values = true)]
        rpc: String,
        /// `hypermesh` package id.
        #[arg(long)]
        package: String,
        /// HyperMesh domain id of the network.
        #[arg(long)]
        domain: u64,
        /// First checkpoint.
        #[arg(long)]
        start: u64,
    },
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args = Args::parse();
    hm_telemetry::init(args.metrics)?;
    let kafka = Kafka {
        brokers: args.brokers,
        prefix: args.prefix,
    };
    let registry = Registry::new(&args.registry);
    let options = Options {
        poll: Duration::from_millis(args.poll_ms),
        rewind_to: args.rewind_to,
    };
    let invalid = |what: &str| ChainError::Config(format!("invalid {what}"));
    match args.chain {
        Chain::Evm {
            rpc,
            escrow,
            contracts,
            start,
            range,
        } => {
            let source = EvmSource::connect(&rpc, escrow, &contracts, start, range).await?;
            run(&kafka, &registry, &source, options).await?;
        }
        Chain::Solana {
            rpc,
            program,
            domain,
            start,
        } => {
            let reader = SolanaReader {
                rpc: SolanaRpc::new(rpc),
                program: program.parse().map_err(|_| invalid("program id"))?,
            };
            let source = SolanaSource::new(reader, domain, start);
            run(&kafka, &registry, &source, options).await?;
        }
        Chain::Sui {
            rpc,
            package,
            domain,
            start,
        } => {
            let package = package.parse().map_err(|_| invalid("package id"))?;
            let source = SuiSource::new(&rpc, package, domain, start)?;
            run(&kafka, &registry, &source, options).await?;
        }
    }
    Ok(())
}
