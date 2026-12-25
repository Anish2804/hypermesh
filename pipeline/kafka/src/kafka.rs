//! Topics and client settings.

use std::time::Duration;

use rdkafka::admin::{AdminClient, AdminOptions, NewTopic, TopicReplication};
use rdkafka::client::DefaultClientContext;
use rdkafka::consumer::{Consumer, ConsumerContext, StreamConsumer};
use rdkafka::error::KafkaError;
use rdkafka::types::RDKafkaErrorCode;
use rdkafka::{ClientConfig, ClientContext};

use crate::{Result, StreamError};

/// The only partition of a chain topic.
pub const PARTITION: i32 = 0;
/// Timeout of metadata requests.
pub const TIMEOUT: Duration = Duration::from_secs(15);
/// A block with all its events is one message, so messages can be large.
const MAX_MESSAGE_BYTES: &str = "8388608";
/// 30 days. A sink that was away longer sees a gap and needs `hm-indexer --rewind-to`.
const RETENTION_MS: &str = "2592000000";

/// Logs client errors, except the end of a partition, which is normal here.
#[derive(Debug, Clone, Copy)]
pub struct Context;

impl ClientContext for Context {
    fn error(&self, error: KafkaError, reason: &str) {
        if !matches!(error, KafkaError::PartitionEOF(_))
            && error.rdkafka_error_code() != Some(RDKafkaErrorCode::PartitionEOF)
        {
            tracing::error!(%error, reason, "kafka client");
        }
    }
}

impl ConsumerContext for Context {}

/// Consumer of a chain topic.
pub type ChainConsumer = StreamConsumer<Context>;

/// Where the stream lives.
#[derive(Debug, Clone)]
pub struct Kafka {
    /// Bootstrap servers.
    pub brokers: String,
    /// First part of all topic names.
    pub prefix: String,
}

impl Kafka {
    /// Topic of a chain.
    pub fn topic(&self, chain: &str) -> String {
        format!("{}.chain.{chain}.v1", self.prefix)
    }

    /// Settings shared by all clients.
    pub fn config(&self) -> ClientConfig {
        let mut config = ClientConfig::new();
        config
            .set("bootstrap.servers", &self.brokers)
            .set("broker.address.family", "v4");
        config
    }

    /// Settings of the indexer's producer. A second producer with the same `transactional_id`
    /// shuts the first one out.
    pub fn producer(&self, transactional_id: &str) -> ClientConfig {
        let mut config = self.config();
        config
            .set("transactional.id", transactional_id)
            .set("message.max.bytes", MAX_MESSAGE_BYTES)
            .set("compression.type", "lz4")
            .set("linger.ms", "0");
        config
    }

    /// A consumer that sees only committed messages. Positions are kept by the caller.
    pub fn consumer(&self) -> Result<ChainConsumer> {
        let mut config = self.config();
        config
            .set("group.id", format!("{}-unused", self.prefix)) // required by the client
            .set("enable.auto.commit", "false")
            .set("enable.partition.eof", "true")
            .set("isolation.level", "read_committed")
            // Applies when a cursor is older than the retained messages. The link rule then
            // reports the gap.
            .set("auto.offset.reset", "earliest")
            .set("fetch.message.max.bytes", MAX_MESSAGE_BYTES)
            .set("fetch.wait.max.ms", "20")
            .set("queued.max.messages.kbytes", "32768");
        Ok(config.create_with_context(Context)?)
    }

    fn admin(&self) -> Result<AdminClient<DefaultClientContext>> {
        Ok(self.config().create()?)
    }

    /// Creates the topic of `chain` unless it exists.
    pub async fn create_topic(&self, chain: &str) -> Result<()> {
        let name = self.topic(chain);
        let topic = NewTopic::new(&name, 1, TopicReplication::Fixed(1))
            .set("cleanup.policy", "delete")
            .set("retention.ms", RETENTION_MS)
            .set("max.message.bytes", MAX_MESSAGE_BYTES);
        let options = AdminOptions::new().operation_timeout(Some(TIMEOUT));
        for result in self.admin()?.create_topics([&topic], &options).await? {
            match result {
                Ok(_) | Err((_, RDKafkaErrorCode::TopicAlreadyExists)) => {}
                Err((name, code)) => {
                    return Err(StreamError::Bad(format!("creating topic {name}: {code}")));
                }
            }
        }
        Ok(())
    }

    /// Deletes a chain's topic. For test runs.
    pub async fn delete_topic(&self, chain: &str) -> Result<()> {
        let options = AdminOptions::new().operation_timeout(Some(TIMEOUT));
        self.admin()?
            .delete_topics(&[&self.topic(chain)], &options)
            .await?;
        Ok(())
    }

    /// First and next offset of a chain's topic.
    pub fn watermarks(&self, consumer: &ChainConsumer, chain: &str) -> Result<(i64, i64)> {
        Ok(consumer.fetch_watermarks(&self.topic(chain), PARTITION, TIMEOUT)?)
    }
}
