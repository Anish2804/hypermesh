//! `hm-indexer`: follows one chain and writes its events to that chain's Kafka topic.
//!
//! The topic is the indexer's only state. At start it reads the end of the topic to find where it
//! stopped, so there is no separate cursor that could disagree with what was published. Messages
//! are written in Kafka transactions under a fixed id: a crash leaves nothing half-written, and a
//! second indexer of the same chain shuts the first one out. See `docs/specs/pipeline.md`.

pub mod evm;
pub mod solana;
pub mod sui;

use std::future::Future;
use std::time::{Duration, Instant};

use futures::StreamExt;
use futures::future::try_join_all;
use hm_chains::ChainError;
use hm_stream::kafka::{Kafka, PARTITION, TIMEOUT};
use hm_stream::link::{Applied, Hash, Links};
use hm_stream::proto::{Block, BlockRef, ChainRecord, Event, Rollback, chain_record::Kind};
use hm_stream::registry::{KnownSchemas, Registry};
use hm_stream::{StreamError, now_ms, wire};
use metrics::{counter, gauge};
use rdkafka::Message;
use rdkafka::error::{KafkaError, RDKafkaErrorCode};
use rdkafka::producer::{FutureProducer, FutureRecord, Producer};
use rdkafka::{Offset, TopicPartitionList, consumer::Consumer};

/// Blocks remembered for finding the common ancestor after a reorg.
const WINDOW: usize = 1_024;
/// Pause after a failed call or session.
const RETRY: Duration = Duration::from_secs(1);

/// Errors of the indexer.
#[derive(Debug, thiserror::Error)]
pub enum IndexerError {
    /// The chain's node failed. Retried.
    #[error(transparent)]
    Chain(#[from] ChainError),
    /// Kafka or the registry failed. The session starts over from the topic.
    #[error(transparent)]
    Stream(#[from] StreamError),
    /// Another indexer of this chain started. Ends the process.
    #[error("another indexer took over this chain")]
    Fenced,
    /// Needs a decision by the operator. Ends the process.
    #[error("{0}")]
    Stop(String),
}

/// Result alias of this crate.
pub type Result<T> = std::result::Result<T, IndexerError>;

impl From<KafkaError> for IndexerError {
    fn from(error: KafkaError) -> Self {
        if error.rdkafka_error_code().is_some_and(is_fenced) {
            Self::Fenced
        } else {
            Self::Stream(error.into())
        }
    }
}

fn is_fenced(code: RDKafkaErrorCode) -> bool {
    matches!(
        code,
        RDKafkaErrorCode::ProducerFenced
            | RDKafkaErrorCode::InvalidProducerEpoch
            | RDKafkaErrorCode::Fenced
    )
}

/// A block read from a chain.
#[derive(Debug, Clone)]
pub struct Found {
    /// Block number, slot or checkpoint.
    pub number: u64,
    /// Its hash.
    pub hash: Hash,
    /// Chain time in Unix milliseconds.
    pub timestamp_ms: u64,
    /// Indexed events in chain order.
    pub events: Vec<Event>,
}

/// What a source found after the current tip.
#[derive(Debug)]
pub enum Step {
    /// The next blocks, oldest first. Descendants of the tip that was passed in.
    Blocks(Vec<Found>),
    /// The tip is no longer on the chain.
    Reorg,
    /// Nothing new.
    Idle,
}

/// A chain to follow.
pub trait Source: Send + Sync {
    /// Stream name, such as `evm-31337`.
    fn chain(&self) -> &str;

    /// First block of the stream.
    fn start(&self) -> u64;

    /// What comes after `tip`, or from the start if there is none. Every block with events must be
    /// in the result; blocks without events may be left out.
    fn next(
        &self,
        tip: Option<(u64, Hash)>,
    ) -> impl Future<Output = std::result::Result<Step, ChainError>> + Send;

    /// Hash of the canonical block at `number`.
    fn hash(
        &self,
        number: u64,
    ) -> impl Future<Output = std::result::Result<Option<Hash>, ChainError>> + Send;
}

/// How to run.
#[derive(Debug, Clone)]
pub struct Options {
    /// Pause when there is nothing new.
    pub poll: Duration,
    /// Publish everything after this block again, once, before following the chain.
    pub rewind_to: Option<u64>,
}

struct Session<'a, S> {
    kafka: &'a Kafka,
    source: &'a S,
    topic: String,
    producer: FutureProducer,
    schema: u32,
    schemas: KnownSchemas,
    links: Links,
}

/// Follows the chain until the process is stopped, another indexer takes over, or an operator has
/// to decide something.
pub async fn run<S: Source>(
    kafka: &Kafka,
    registry: &Registry,
    source: &S,
    mut options: Options,
) -> Result<()> {
    loop {
        let result = async {
            let mut session = Session::open(kafka, registry, source).await?;
            if let Some(number) = options.rewind_to {
                session.rewind(number).await?;
                options.rewind_to = None;
            }
            session.follow(options.poll).await
        }
        .await;
        match result {
            Err(error @ (IndexerError::Fenced | IndexerError::Stop(_))) => return Err(error),
            Err(error) => {
                counter!("hm_indexer_restarts_total", "chain" => source.chain().to_owned())
                    .increment(1);
                tracing::warn!(chain = source.chain(), %error, "starting over from the topic");
                tokio::time::sleep(RETRY).await;
            }
            Ok(()) => return Ok(()),
        }
    }
}

fn reference((number, hash): (u64, Hash)) -> BlockRef {
    BlockRef {
        number,
        hash: hash.to_vec(),
    }
}

impl<'a, S: Source> Session<'a, S> {
    async fn open(kafka: &'a Kafka, registry: &Registry, source: &'a S) -> Result<Self> {
        let chain = source.chain();
        let schema = registry.register().await?;
        kafka.create_topic(chain).await?;
        let id = format!("{}-indexer-{chain}", kafka.prefix);
        let producer: FutureProducer = kafka.producer(&id).create()?;
        // Shuts out older producers and aborts what they left open. Only then is the end of the
        // topic final.
        tokio::task::block_in_place(|| producer.init_transactions(TIMEOUT))?;
        let mut session = Self {
            kafka,
            source,
            topic: kafka.topic(chain),
            producer,
            schema,
            schemas: KnownSchemas::new(registry.clone()),
            links: Links::new(WINDOW),
        };
        session.links = session.load(WINDOW).await?;
        if session.links.tip().is_none() {
            session.links = session.load(usize::MAX).await?;
        }
        tracing::info!(chain, tip = ?session.links.tip().map(|t| t.0), "indexing");
        Ok(session)
    }

    /// Rebuilds the last `window` blocks from the end of the topic.
    async fn load(&mut self, window: usize) -> Result<Links> {
        let mut links = Links::new(window);
        let consumer = self.kafka.consumer()?;
        let (low, high) =
            tokio::task::block_in_place(|| self.kafka.watermarks(&consumer, self.source.chain()))?;
        if low == high {
            return Ok(links);
        }
        // Rollbacks and transaction markers take up offsets too.
        let span = i64::try_from(window.saturating_mul(4)).unwrap_or(i64::MAX);
        let from = high.saturating_sub(span).max(low);
        let mut position = TopicPartitionList::new();
        position.add_partition_offset(&self.topic, PARTITION, Offset::Offset(from))?;
        consumer.assign(&position)?;
        loop {
            let message = tokio::time::timeout(TIMEOUT, consumer.recv())
                .await
                .map_err(|_| StreamError::Bad("timeout while reading the topic".into()))?;
            match message {
                Ok(message) => {
                    let payload = message.payload().unwrap_or_default();
                    match self.schemas.read(payload, self.source.chain()).await {
                        Ok(record) => {
                            links.apply(&record);
                        }
                        Err(StreamError::Bad(error)) => {
                            tracing::warn!(offset = message.offset(), error, "skipping a message");
                        }
                        Err(other) => return Err(other.into()),
                    }
                }
                Err(KafkaError::PartitionEOF(_)) => return Ok(links),
                Err(error) => return Err(error.into()),
            }
        }
    }

    /// Writes the records in one transaction and applies them to `links`.
    async fn publish(&mut self, kinds: Vec<Kind>) -> Result<()> {
        let chain = self.source.chain();
        let records: Vec<ChainRecord> = kinds
            .into_iter()
            .map(|kind| ChainRecord {
                chain: chain.to_owned(),
                kind: Some(kind),
            })
            .collect();
        if let Err(error) = self.transact(&records).await {
            // A fenced producer fails its sends with "purged". Only the client knows the reason,
            // and starting over would take the chain back from the newer indexer.
            let fatal = self.producer.client().fatal_error();
            return Err(match fatal {
                Some((code, _)) if is_fenced(code) => IndexerError::Fenced,
                _ => error,
            });
        }
        for record in &records {
            if self.links.apply(record) != Applied::Changed {
                return Err(IndexerError::Stop(format!(
                    "published a record that doesn't connect: {record:?}"
                )));
            }
        }
        if let Some((number, _)) = self.links.tip() {
            #[allow(clippy::cast_precision_loss)]
            gauge!("hm_indexer_tip", "chain" => chain.to_owned()).set(number as f64);
        }
        Ok(())
    }

    async fn transact(&self, records: &[ChainRecord]) -> Result<()> {
        self.producer.begin_transaction()?;
        let sends = records.iter().map(|record| async {
            let payload = wire::encode(self.schema, record);
            let message = FutureRecord::<(), _>::to(&self.topic)
                .partition(PARTITION)
                .payload(&payload);
            self.producer
                .send(message, TIMEOUT)
                .await
                .map_err(|(error, _)| error)
        });
        try_join_all(sends).await?;
        // Dropping the producer on an error leaves the transaction open. The next session's
        // `init_transactions` aborts it.
        tokio::task::block_in_place(|| self.producer.commit_transaction(TIMEOUT))?;
        Ok(())
    }

    async fn roll_back(&mut self, to: Option<(u64, Hash)>) -> Result<()> {
        let rollback = Rollback {
            to: to.map(reference),
            observed_at_ms: now_ms(),
        };
        self.publish(vec![Kind::Rollback(rollback)]).await
    }

    /// Newest indexed block at or below `limit` that is still on the chain.
    async fn ancestor(&self, limit: u64) -> Result<Option<(u64, Hash)>> {
        for (number, hash) in self.links.newest_first().filter(|(n, _)| *n <= limit) {
            if self.source.hash(number).await? == Some(hash) {
                return Ok(Some((number, hash)));
            }
        }
        Ok(None)
    }

    async fn reorg(&mut self) -> Result<()> {
        let mut to = self.ancestor(u64::MAX).await?;
        if to.is_none() && !self.links.is_whole() {
            self.links = self.load(usize::MAX).await?;
            to = self.ancestor(u64::MAX).await?;
            if to.is_none() && !self.links.is_whole() {
                return Err(IndexerError::Stop(
                    "the reorg goes back further than the topic; use --rewind-to".into(),
                ));
            }
        }
        if to.is_some() && to == self.links.tip() {
            return Ok(()); // Nodes disagreed for a moment.
        }
        let chain = self.source.chain();
        let from = self.links.tip().map(|t| t.0);
        tracing::warn!(chain, ?from, to = ?to.map(|t| t.0), "reorg");
        counter!("hm_indexer_reorgs_total", "chain" => chain.to_owned()).increment(1);
        self.roll_back(to).await
    }

    async fn rewind(&mut self, number: u64) -> Result<()> {
        let to = if number < self.source.start() {
            None
        } else {
            self.links = self.load(usize::MAX).await?;
            let to = self.ancestor(number).await?;
            if to.is_none() && !self.links.is_whole() {
                return Err(IndexerError::Stop(format!(
                    "the topic has no block at or below {number}; rewind to before the start block"
                )));
            }
            to
        };
        tracing::warn!(to = ?to.map(|t| t.0), "rewinding");
        self.roll_back(to).await
    }

    async fn follow(&mut self, poll: Duration) -> Result<()> {
        let (start, from) = (Instant::now(), self.links.tip().map(|t| t.0));
        let mut behind = true;
        loop {
            match self.source.next(self.links.tip()).await {
                Ok(Step::Blocks(blocks)) if !blocks.is_empty() => self.extend(blocks).await?,
                Ok(Step::Blocks(_) | Step::Idle) => {
                    if std::mem::take(&mut behind) {
                        let to = self.links.tip().map(|t| t.0);
                        let (chain, elapsed) = (self.source.chain(), start.elapsed());
                        tracing::info!(chain, ?from, ?to, ?elapsed, "caught up");
                    }
                    tokio::time::sleep(poll).await;
                }
                Ok(Step::Reorg) => match self.reorg().await {
                    Err(IndexerError::Chain(error)) => self.failed(&error).await,
                    other => other?,
                },
                Err(error) => self.failed(&error).await,
            }
        }
    }

    async fn failed(&self, error: &ChainError) {
        let chain = self.source.chain();
        counter!("hm_indexer_rpc_errors_total", "chain" => chain.to_owned()).increment(1);
        tracing::warn!(chain, %error, "chain read failed, retrying");
        tokio::time::sleep(RETRY).await;
    }

    async fn extend(&mut self, blocks: Vec<Found>) -> Result<()> {
        let observed_at_ms = now_ms();
        let mut prev = self.links.tip();
        let mut events = 0;
        let kinds = blocks
            .into_iter()
            .map(|found| {
                events += found.events.len() as u64;
                let id = (found.number, found.hash);
                Kind::Block(Block {
                    id: Some(reference(id)),
                    prev: prev.replace(id).map(reference),
                    timestamp_ms: found.timestamp_ms,
                    observed_at_ms,
                    events: found.events,
                })
            })
            .collect();
        self.publish(kinds).await?;
        counter!("hm_indexer_events_total", "chain" => self.source.chain().to_owned())
            .increment(events);
        Ok(())
    }
}

/// Runs `calls`, `parallel` at a time, and returns their results in order up to the first failure. An
/// error only if the first call fails: a node that refuses some requests must not undo the progress
/// made between them.
///
/// Not an `async fn`: the iterator must be gone before the first await, or its closure's lifetimes
/// keep the caller's future from being `Send`.
pub(crate) fn progress<T, F>(
    parallel: usize,
    calls: impl IntoIterator<Item = F>,
) -> impl Future<Output = std::result::Result<Vec<T>, ChainError>>
where
    F: Future<Output = std::result::Result<T, ChainError>>,
{
    let calls: Vec<F> = calls.into_iter().collect();
    async move {
        let mut results = std::pin::pin!(futures::stream::iter(calls).buffered(parallel));
        let mut done = Vec::new();
        while let Some(result) = results.next().await {
            match result {
                Ok(value) => done.push(value),
                Err(error) if done.is_empty() => return Err(error),
                Err(error) => {
                    tracing::debug!(%error, done = done.len(), "keeping what was read");
                    break;
                }
            }
        }
        Ok(done)
    }
}

/// For chains read at finality: empty blocks are only published this often, to move the tip.
pub(crate) const HEARTBEAT_MS: u64 = 10_000;

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_failure_keeps_the_results_before_it_and_no_later_ones() {
        let call = |n: u32, bad: u32| async move {
            if n == bad {
                Err(ChainError::Rpc("429".into()))
            } else {
                Ok(n)
            }
        };
        for parallel in [1, 6] {
            let done = progress(parallel, (0..9).map(|n| call(n, 4))).await;
            assert_eq!(done.ok(), Some(vec![0, 1, 2, 3]));
            assert!(
                progress(parallel, (0..9).map(|n| call(n, 0)))
                    .await
                    .is_err()
            );
        }
    }
}
