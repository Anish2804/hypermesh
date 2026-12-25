//! `hm-consumers`: applies the chain topics to TimescaleDB and Redis.
//!
//! A sink stores its position in the topic together with the data, in one database transaction or
//! one Redis script. A crash therefore can't lose or repeat a message, and Kafka's own consumer
//! offsets aren't used. Both follow the link rule of `hm_stream::link`. See `docs/specs/pipeline.md`.

pub mod redis;
pub mod timescale;

use std::future::Future;
use std::time::Duration;

use futures::FutureExt;
use hm_stream::kafka::{ChainConsumer, Kafka, PARTITION};
use hm_stream::proto::{ChainRecord, chain_record::Kind};
use hm_stream::registry::{KnownSchemas, Registry};
use hm_stream::{StreamError, now_ms};
use metrics::{counter, gauge, histogram};
use rdkafka::Message;
use rdkafka::consumer::Consumer;
use rdkafka::error::KafkaError;
use rdkafka::{Offset, TopicPartitionList};

/// A batch ends at this many messages, or when no more are waiting.
const BATCH_MESSAGES: usize = 1_000;
/// Or at this many payload bytes.
const BATCH_BYTES: usize = 4 * 1024 * 1024;
/// Pause after a failure.
const RETRY: Duration = Duration::from_secs(1);

/// Errors of the sinks. All are retried from the stored position.
#[derive(Debug, thiserror::Error)]
pub enum SinkError {
    /// Kafka or the schema registry.
    #[error(transparent)]
    Stream(#[from] StreamError),
    /// TimescaleDB.
    #[error("timescaledb: {0}")]
    Sql(#[from] sqlx::Error),
    /// Migrations.
    #[error("migration: {0}")]
    Migrate(#[from] sqlx::migrate::MigrateError),
    /// Redis.
    #[error("redis: {0}")]
    Redis(#[from] ::redis::RedisError),
}

impl From<KafkaError> for SinkError {
    fn from(error: KafkaError) -> Self {
        Self::Stream(error.into())
    }
}

/// Result alias of this crate.
pub type Result<T> = std::result::Result<T, SinkError>;

/// One message of the topic.
#[derive(Debug)]
pub struct Item {
    /// Its offset.
    pub offset: i64,
    /// The record, or why it can't be used.
    pub content: std::result::Result<ChainRecord, Bad>,
}

/// A message no consumer can use.
#[derive(Debug)]
pub struct Bad {
    /// What is wrong with it.
    pub error: String,
    /// The message as received.
    pub payload: Vec<u8>,
}

/// What a write did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Written {
    /// Applied. The flag tells whether the sink is now waiting for missing blocks.
    Done {
        /// Blocks are missing.
        gap: bool,
    },
    /// The stored position isn't the expected one, because another process or an operator moved it.
    /// Nothing was written.
    Moved,
}

/// Where the stream is written to.
pub trait Sink: Send {
    /// Name for logs and metrics.
    const NAME: &'static str;

    /// Offset of the next message to read.
    fn position(&mut self, chain: &str) -> impl Future<Output = Result<i64>> + Send;

    /// Applies `items` and moves the position from `expected` past them, atomically.
    fn write(
        &mut self,
        kafka_topic: &str,
        chain: &str,
        expected: i64,
        items: &[Item],
    ) -> impl Future<Output = Result<Written>> + Send;
}

/// Applies the topic of `chain` to `sink` until the process stops.
pub async fn follow<S: Sink>(kafka: &Kafka, registry: &Registry, chain: &str, mut sink: S) {
    let labels = [("sink", S::NAME.to_owned()), ("chain", chain.to_owned())];
    let mut schemas = KnownSchemas::new(registry.clone());
    loop {
        if let Err(error) = session(kafka, &mut schemas, chain, &mut sink, &labels).await {
            counter!("hm_sink_errors_total", &labels).increment(1);
            tracing::warn!(sink = S::NAME, chain, %error, "retrying from the stored position");
        }
        tokio::time::sleep(RETRY).await;
    }
}

async fn session<S: Sink>(
    kafka: &Kafka,
    schemas: &mut KnownSchemas,
    chain: &str,
    sink: &mut S,
    labels: &[(&'static str, String); 2],
) -> Result<()> {
    let topic = kafka.topic(chain);
    let mut position = sink.position(chain).await?;
    let consumer = kafka.consumer()?;
    let mut assignment = TopicPartitionList::new();
    assignment.add_partition_offset(&topic, PARTITION, Offset::Offset(position))?;
    consumer.assign(&assignment)?;
    tracing::info!(sink = S::NAME, chain, position, "following");
    let mut waiting = false;
    loop {
        let items = batch(&consumer, schemas, chain).await?;
        let Some(last) = items.last() else { continue };
        let next = last.offset + 1;
        match sink.write(&topic, chain, position, &items).await? {
            Written::Moved => {
                tracing::warn!(
                    sink = S::NAME,
                    chain,
                    "the position was moved, starting over"
                );
                return Ok(());
            }
            Written::Done { gap } => {
                if gap && !waiting {
                    tracing::error!(
                        sink = S::NAME,
                        chain,
                        "blocks are missing; run hm-indexer with --rewind-to"
                    );
                }
                waiting = gap;
                gauge!("hm_sink_gap", labels).set(f64::from(u8::from(gap)));
            }
        }
        position = next;
        observe(&items, labels);
    }
}

fn observe(items: &[Item], labels: &[(&'static str, String); 2]) {
    let now = now_ms();
    for item in items {
        match &item.content {
            Ok(record) => {
                if let Some(Kind::Block(block)) = &record.kind {
                    counter!("hm_sink_events_total", labels).increment(block.events.len() as u64);
                    let latency = Duration::from_millis(now.saturating_sub(block.observed_at_ms));
                    histogram!("hm_sink_latency_seconds", labels).record(latency);
                }
            }
            Err(bad) => {
                counter!("hm_sink_dead_letters_total", labels).increment(1);
                tracing::error!(
                    sink = labels[0].1,
                    offset = item.offset,
                    error = bad.error,
                    "unusable message"
                );
            }
        }
    }
}

/// Waits for a message, then takes what is already there.
async fn batch(
    consumer: &ChainConsumer,
    schemas: &mut KnownSchemas,
    chain: &str,
) -> Result<Vec<Item>> {
    let (mut items, mut bytes) = (Vec::new(), 0);
    while items.len() < BATCH_MESSAGES && bytes < BATCH_BYTES {
        let received = if items.is_empty() {
            Some(consumer.recv().await)
        } else {
            consumer.recv().now_or_never()
        };
        let message = match received {
            None | Some(Err(KafkaError::PartitionEOF(_))) => break,
            Some(message) => message?,
        };
        let payload = message.payload().unwrap_or_default();
        bytes += payload.len();
        let content = match schemas.read(payload, chain).await {
            Ok(record) => Ok(record),
            Err(StreamError::Bad(error)) => Err(Bad {
                error,
                payload: payload.to_vec(),
            }),
            // The registry is unreachable. That says nothing about the message.
            Err(other) => return Err(other.into()),
        };
        items.push(Item {
            offset: message.offset(),
            content,
        });
    }
    Ok(items)
}
