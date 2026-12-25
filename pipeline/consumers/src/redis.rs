//! Redis sink: the most recent blocks of every stream, for fast reads.
//!
//! Keys, with `P` as the prefix and `C` as the chain:
//! - `P:chain:C` hash: `next` offset, `gap`, `tip`, `tip_hash`, `tip_time`, `events`, `whole`
//! - `P:blocks:C` sorted set of block numbers
//! - `P:hash:C`, `P:events:C`, `P:refs:C`, `P:written:C` hashes by block number
//! - `P:intent:ID` hash: one event as JSON per `chain:block:index`
//!
//! Old blocks are dropped to bound the memory. TimescaleDB has the full history.

use alloy::primitives::hex;
use hm_stream::proto::chain_record::Kind;
use hm_stream::proto::{Block, BlockRef};
use hm_stream::view::view;
use redis::Script;
use redis::aio::ConnectionManager;
use serde_json::json;

use crate::{Item, Result, Sink, Written};

/// How much to keep per chain.
#[derive(Debug, Clone, Copy)]
pub struct Limits {
    /// Blocks.
    pub blocks: usize,
    /// Events.
    pub events: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            blocks: 10_000,
            events: 50_000,
        }
    }
}

/// Writes to one Redis server.
#[derive(Clone)]
pub struct Redis {
    connection: ConnectionManager,
    prefix: String,
    limits: Limits,
    apply: Script,
}

impl Redis {
    /// Connects to `url`. All keys start with `prefix`.
    pub async fn connect(url: &str, prefix: &str, limits: Limits) -> Result<Self> {
        let client = redis::Client::open(url)?;
        Ok(Self {
            connection: ConnectionManager::new(client).await?,
            prefix: prefix.to_owned(),
            limits,
            apply: Script::new(include_str!("apply.lua")),
        })
    }
}

fn push_ref(args: &mut Vec<String>, block: Option<&BlockRef>) {
    args.push(block.map_or(String::new(), |b| b.number.to_string()));
    args.push(block.map_or(String::new(), |b| hex::encode(&b.hash)));
}

/// `B number hash prev prev_hash time events count [intent index event]*`
fn push_block(args: &mut Vec<String>, block: &Block) {
    let number = block.id.as_ref().map_or(0, |id| id.number);
    let mut events = Vec::with_capacity(block.events.len());
    let mut intents = Vec::new();
    for event in &block.events {
        let Some(seen) = view(event) else {
            continue; // `wire::decode` rejects events without a body.
        };
        let body = json!({
            "block": number,
            "time": block.timestamp_ms,
            "index": event.index,
            "kind": seen.kind,
            "tx": hex::encode_prefixed(&event.tx),
            "emitter": hex::encode_prefixed(&event.emitter),
            "account": seen.account.map(hex::encode_prefixed),
            "intent": seen.intent_id.as_ref().map(hex::encode_prefixed),
            "data": seen.data,
        })
        .to_string();
        if let Some(id) = seen.intent_id {
            intents.extend([hex::encode(id), event.index.to_string(), body.clone()]);
        }
        events.push(body);
    }
    args.push("B".into());
    push_ref(args, block.id.as_ref());
    push_ref(args, block.prev.as_ref());
    args.push(block.timestamp_ms.to_string());
    args.push(events.len().to_string());
    args.push(format!("[{}]", events.join(",")));
    args.push((intents.len() / 3).to_string());
    args.extend(intents);
}

impl Sink for Redis {
    const NAME: &'static str = "redis";

    async fn position(&mut self, chain: &str) -> Result<i64> {
        let next: Option<i64> = redis::cmd("HGET")
            .arg(format!("{}:chain:{chain}", self.prefix))
            .arg("next")
            .query_async(&mut self.connection)
            .await?;
        Ok(next.unwrap_or(0))
    }

    async fn write(
        &mut self,
        _topic: &str,
        chain: &str,
        expected: i64,
        items: &[Item],
    ) -> Result<Written> {
        let next = items.last().map_or(expected, |i| i.offset + 1);
        let mut args = vec![
            chain.to_owned(),
            expected.to_string(),
            next.to_string(),
            self.limits.blocks.to_string(),
            self.limits.events.to_string(),
        ];
        // Unusable messages are kept by the TimescaleDB sink.
        for item in items {
            let Ok(record) = &item.content else { continue };
            args.push(item.offset.to_string());
            match &record.kind {
                Some(Kind::Block(block)) => push_block(&mut args, block),
                Some(Kind::Rollback(rollback)) => {
                    args.push("R".into());
                    push_ref(&mut args, rollback.to.as_ref());
                }
                None => {
                    args.pop();
                }
            }
        }
        let reply: String = self
            .apply
            .key(&self.prefix)
            .arg(args)
            .invoke_async(&mut self.connection)
            .await?;
        Ok(match reply.as_str() {
            "moved" => Written::Moved,
            other => Written::Done {
                gap: other == "gap",
            },
        })
    }
}
