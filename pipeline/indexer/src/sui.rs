//! Sui source: `IntentFilled` events of the `intent_filler` module, from certified checkpoints.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};

use alloy::primitives::{Address, B256};
use futures::StreamExt;
use hm_chains::{ChainError, Result, sui::connect};
use hm_stream::link::Hash;
use hm_stream::now_ms;
use hm_stream::proto;
use hm_types::ObservedFill;
use serde::Deserialize;
use sui_rpc::Client;
use sui_rpc::field::{FieldMask, FieldMaskUtil};
use sui_rpc::proto::sui::rpc::v2::{
    Checkpoint, Event, EventFilter, EventLiteral, EventTerm, EventTypeFilter, GetCheckpointRequest,
    ListEventsRequest, QueryEndReason, event_literal::Predicate,
};
use sui_sdk_types::{Address as SuiAddress, Digest};

use crate::solana::filled;
use crate::{Found, HEARTBEAT_MS, Source, Step, progress};

/// BCS layout of `intent_filler::IntentFilled`.
#[derive(Debug, Deserialize)]
#[cfg_attr(test, derive(serde::Serialize))]
struct IntentFilled {
    intent_id: Vec<u8>,
    solver: Vec<u8>,
    _record: SuiAddress,
    output_token: Vec<u8>,
    output_amount: u64,
    recipient: SuiAddress,
    fill_timestamp: u64,
}

/// Follows the fill module on one network.
pub struct SuiSource {
    client: Client,
    package: SuiAddress,
    chain: String,
    start: u64,
    published: AtomicU64,
}

fn malformed(what: &str) -> ChainError {
    ChainError::Data(format!("sui: {what}"))
}

fn rpc(status: &tonic::Status) -> ChainError {
    ChainError::Rpc(status.message().to_owned())
}

fn parse(contents: &[u8], digest: &Digest) -> Result<ObservedFill> {
    let event: IntentFilled = bcs::from_bytes(contents).map_err(|_| malformed("event"))?;
    Ok(ObservedFill {
        intent_id: B256::try_from(&event.intent_id[..]).map_err(|_| malformed("intent id"))?,
        tx_ref: B256::from(digest.into_inner()),
        output_token: B256::try_from(&event.output_token[..]).map_err(|_| malformed("token"))?,
        output_amount: event.output_amount,
        recipient: B256::from(event.recipient.into_inner()),
        solver: Address::try_from(&event.solver[..]).map_err(|_| malformed("solver"))?,
        timestamp: event.fill_timestamp,
    })
}

impl SuiSource {
    /// Follows `package` from checkpoint `start` on. `domain` is the HyperMesh domain id.
    pub fn new(url: &str, package: SuiAddress, domain: u64, start: u64) -> Result<Self> {
        Ok(Self {
            client: connect(url)?,
            package,
            chain: format!("sui-{domain}"),
            start,
            published: AtomicU64::new(0),
        })
    }

    /// A checkpoint by number, or the latest one.
    async fn checkpoint(&self, number: Option<u64>) -> Result<Option<Checkpoint>> {
        let mut request = GetCheckpointRequest::default().with_read_mask(FieldMask::from_paths([
            "sequence_number",
            "digest",
            "summary.timestamp",
        ]));
        if let Some(number) = number {
            request = request.with_sequence_number(number);
        }
        match self
            .client
            .clone()
            .ledger_client()
            .get_checkpoint(request)
            .await
        {
            Ok(reply) => Ok(reply.into_inner().checkpoint),
            Err(e) if e.code() == tonic::Code::NotFound => Ok(None),
            Err(e) => Err(rpc(&e)),
        }
    }

    /// Fill events in `from..=head`, in ledger order.
    async fn events(&self, from: u64, head: u64) -> Result<Vec<Event>> {
        let event_type = format!("{}::intent_filler::IntentFilled", self.package);
        let event_type = EventTypeFilter::default().with_event_type(event_type);
        let mut literal = EventLiteral::default();
        literal.predicate = Some(Predicate::EventType(event_type));
        let term = EventTerm::default().with_literals(vec![literal]);
        let request = ListEventsRequest::default()
            .with_start_checkpoint(from)
            .with_end_checkpoint(head + 1)
            .with_filter(EventFilter::default().with_terms(vec![term]))
            .with_read_mask(FieldMask::from_paths([
                "contents",
                "checkpoint",
                "transaction_digest",
                "transaction_index",
                "event_index",
            ]));
        let mut pages = std::pin::pin!(self.client.list_events(request));
        let mut events = Vec::new();
        let mut complete = false;
        while let Some(page) = pages.next().await {
            let page = page.map_err(|e| rpc(&e))?;
            events.extend(page.event);
            if let Some(end) = page.end {
                complete = end.reason == Some(QueryEndReason::CheckpointBound as i32);
            }
        }
        // The event index can be behind the latest checkpoint. Then the range isn't covered yet.
        if complete {
            Ok(events)
        } else {
            Err(ChainError::Rpc(
                "events are not indexed up to the head yet".into(),
            ))
        }
    }

    async fn found(&self, number: u64, listed: &[Event]) -> Result<Found> {
        let checkpoint = self
            .checkpoint(Some(number))
            .await?
            .ok_or_else(|| malformed("missing checkpoint"))?;
        let (hash, timestamp_ms) = identity(&checkpoint)?;
        let mut events = Vec::new();
        for event in listed {
            let digest: Digest = event
                .transaction_digest()
                .parse()
                .map_err(|_| malformed("digest"))?;
            let fill = parse(event.contents().value(), &digest)?;
            events.push(proto::Event {
                index: u32::try_from(events.len()).map_err(|_| malformed("event count"))?,
                tx: digest.into_inner().to_vec(),
                emitter: self.package.into_inner().to_vec(),
                body: Some(filled(&fill)),
            });
        }
        Ok(Found {
            number,
            hash,
            timestamp_ms,
            events,
        })
    }
}

fn identity(checkpoint: &Checkpoint) -> Result<(Hash, u64)> {
    let digest: Digest = checkpoint
        .digest()
        .parse()
        .map_err(|_| malformed("checkpoint digest"))?;
    let time = checkpoint
        .summary()
        .timestamp
        .ok_or_else(|| malformed("checkpoint time"))?;
    let ms = u64::try_from(time.seconds).unwrap_or(0) * 1_000
        + u64::try_from(time.nanos).unwrap_or(0) / 1_000_000;
    Ok((digest.into_inner(), ms))
}

impl Source for SuiSource {
    fn chain(&self) -> &str {
        &self.chain
    }

    fn start(&self) -> u64 {
        self.start
    }

    async fn next(&self, tip: Option<(u64, Hash)>) -> Result<Step> {
        let head = self
            .checkpoint(None)
            .await?
            .and_then(|c| c.sequence_number)
            .ok_or_else(|| malformed("no latest checkpoint"))?;
        let from = tip.map_or(self.start, |(number, _)| number + 1);
        if head < from {
            return Ok(Step::Idle);
        }
        let listed = self.events(from, head).await?;
        let now = now_ms();
        let quiet = now.saturating_sub(self.published.load(Ordering::Relaxed)) < HEARTBEAT_MS;
        if listed.is_empty() && quiet {
            return Ok(Step::Idle);
        }
        let mut checkpoints: BTreeMap<u64, Vec<Event>> = BTreeMap::new();
        for event in listed {
            let number = event.checkpoint.ok_or_else(|| malformed("no checkpoint"))?;
            checkpoints.entry(number).or_default().push(event);
        }
        checkpoints.entry(head).or_default();
        let blocks = progress(6, checkpoints.iter().map(|(n, e)| self.found(*n, e))).await?;
        self.published.store(now, Ordering::Relaxed);
        Ok(Step::Blocks(blocks))
    }

    async fn hash(&self, number: u64) -> Result<Option<Hash>> {
        let checkpoint = self.checkpoint(Some(number)).await?;
        checkpoint.map(|c| Ok(identity(&c)?.0)).transpose()
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    #[test]
    fn reads_the_move_event() {
        let event = IntentFilled {
            intent_id: vec![1; 32],
            solver: vec![2; 20],
            _record: SuiAddress::new([3; 32]),
            output_token: vec![4; 32],
            output_amount: 5,
            recipient: SuiAddress::new([6; 32]),
            fill_timestamp: 7,
        };
        let digest = Digest::new([8; 32]);
        let fill = parse(&bcs::to_bytes(&event).unwrap(), &digest).unwrap();
        assert_eq!(fill.solver, Address::repeat_byte(2));
        assert_eq!(fill.recipient, B256::repeat_byte(6));
        assert_eq!((fill.output_amount, fill.timestamp), (5, 7));
        assert_eq!(fill.tx_ref, B256::repeat_byte(8));
        let short = IntentFilled {
            solver: vec![2; 19],
            ..event
        };
        assert!(parse(&bcs::to_bytes(&short).unwrap(), &digest).is_err());
    }
}
