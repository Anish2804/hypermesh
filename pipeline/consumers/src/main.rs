//! Runs one sink for one or more chains.

use std::net::SocketAddr;

use clap::{Parser, Subcommand};
use futures::future::join_all;
use hm_consumers::redis::{Limits, Redis};
use hm_consumers::timescale::Timescale;
use hm_consumers::{Sink, follow};
use hm_stream::kafka::Kafka;
use hm_stream::registry::Registry;

/// Applies the chain topics to a database.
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
    /// Streams to follow, such as `evm-11155111,solana-1002`.
    #[arg(long, value_delimiter = ',', required = true)]
    chains: Vec<String>,
    #[command(subcommand)]
    target: Target,
}

#[derive(Debug, Subcommand)]
enum Target {
    /// Full history.
    Timescale {
        /// Postgres URL.
        #[arg(long, env = "DATABASE_URL", hide_env_values = true)]
        url: String,
    },
    /// Recent blocks.
    Redis {
        /// Redis URL.
        #[arg(long, env = "REDIS_URL", hide_env_values = true)]
        url: String,
        /// Blocks kept per chain.
        #[arg(long, default_value_t = Limits::default().blocks)]
        max_blocks: usize,
        /// Events kept per chain.
        #[arg(long, default_value_t = Limits::default().events)]
        max_events: usize,
    },
}

async fn all<S: Sink + Clone>(kafka: &Kafka, registry: &Registry, chains: &[String], sink: S) {
    join_all(
        chains
            .iter()
            .map(|chain| follow(kafka, registry, chain, sink.clone())),
    )
    .await;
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
    match args.target {
        Target::Timescale { url } => {
            let sink = Timescale::connect(&url).await?;
            all(&kafka, &registry, &args.chains, sink).await;
        }
        Target::Redis {
            url,
            max_blocks,
            max_events,
        } => {
            let limits = Limits {
                blocks: max_blocks,
                events: max_events,
            };
            let sink = Redis::connect(&url, &kafka.prefix, limits).await?;
            all(&kafka, &registry, &args.chains, sink).await;
        }
    }
    Ok(())
}
