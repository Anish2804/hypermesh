//! `hm-stream`: what the indexer writes to Kafka and the sinks read from it.
//!
//! One topic with one partition per chain, so Kafka keeps the order. Messages are linked: every
//! block names the block before it, and a reorg is a message of its own. See `docs/specs/pipeline.md`.

pub mod kafka;
pub mod link;
pub mod registry;
pub mod view;
pub mod wire;

/// Generated from `proto/chain_record.proto`.
#[allow(missing_docs, clippy::all)]
pub mod proto {
    include!(concat!(env!("OUT_DIR"), "/hypermesh.v1.rs"));
}

/// The schema as registered.
pub const SCHEMA: &str = include_str!("../proto/chain_record.proto");

/// Errors of this crate.
#[derive(Debug, thiserror::Error)]
pub enum StreamError {
    /// Kafka failed.
    #[error("kafka: {0}")]
    Kafka(#[from] rdkafka::error::KafkaError),
    /// The schema registry failed or refused the schema.
    #[error("schema registry: {0}")]
    Registry(String),
    /// A message that no consumer can use.
    #[error("bad message: {0}")]
    Bad(String),
}

/// Result alias of this crate.
pub type Result<T> = std::result::Result<T, StreamError>;

/// Wall clock in Unix milliseconds.
pub fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}
