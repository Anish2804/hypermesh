//! Compares the sinks with the chain itself. The expected state is read from the node here and
//! never from the indexer.

use std::collections::{BTreeMap, BTreeSet};
use std::time::{Duration, Instant};

use alloy::primitives::{Address, hex};
use alloy::providers::Provider;
use alloy::rpc::types::Filter;
use hm_chains::evm::{Escrow, IntentBook};
use hm_e2e::Res;
use hm_types::Status;
use redis::AsyncCommands;
use redis::aio::MultiplexedConnection;
use serde::Serialize;
use sqlx::{PgPool, Row};

/// Position, block hash, transaction and emitter of an event.
type Key = (u64, u32, Vec<u8>, Vec<u8>, Vec<u8>);

/// Differences between the chain and the sinks. All zero in a correct run.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Differences {
    pub timescale_missing: usize,
    pub timescale_extra: usize,
    pub timescale_duplicates: usize,
    pub redis_missing: usize,
    pub redis_extra: usize,
    /// Intents whose status isn't the contract's.
    pub wrong_intents: usize,
    /// Broken links between stored blocks.
    pub broken_links: i64,
    pub open_gaps: usize,
}

/// What was compared.
#[derive(Debug, Clone, Default, Serialize)]
pub struct Audit {
    pub events: usize,
    pub intents: usize,
    pub differences: Differences,
}

pub struct Auditor {
    pub escrow: Escrow,
    pub contracts: Vec<Address>,
    pub chain: String,
    pub pool: PgPool,
    pub redis: MultiplexedConnection,
    pub prefix: String,
}

fn status_of(kind: &str) -> Option<Status> {
    match kind {
        "IntentOpened" => Some(Status::Open),
        "IntentClaimed" => Some(Status::Claimed),
        "IntentSettled" => Some(Status::Settled),
        "IntentRefunded" => Some(Status::Refunded),
        "IntentCancelled" => Some(Status::Cancelled),
        _ => None,
    }
}

impl Auditor {
    fn key(&self, name: &str) -> String {
        format!("{}:{name}:{}", self.prefix, self.chain)
    }

    async fn head(&self) -> Res<(u64, Vec<u8>)> {
        let block = self
            .escrow
            .contract
            .provider()
            .get_block_by_number(alloy::eips::BlockNumberOrTag::Latest)
            .await?
            .ok_or("no head")?;
        Ok((block.header.number, block.header.hash.to_vec()))
    }

    pub async fn timescale_tip(&self) -> Res<Option<(u64, Vec<u8>)>> {
        let row: Option<(i64, Vec<u8>)> = sqlx::query_as(
            "SELECT number, hash FROM chain_blocks WHERE chain = $1 ORDER BY number DESC LIMIT 1",
        )
        .bind(&self.chain)
        .fetch_optional(&self.pool)
        .await?;
        Ok(row.map(|(n, h)| (n.unsigned_abs(), h)))
    }

    pub async fn redis_tip(&self) -> Res<Option<(u64, Vec<u8>)>> {
        let mut redis = self.redis.clone();
        let (tip, hash): (Option<String>, Option<String>) =
            redis.hmget(self.key("chain"), &["tip", "tip_hash"]).await?;
        match (tip.as_deref().map(str::parse), hash) {
            (Some(Ok(number)), Some(hash)) => Ok(Some((number, hex::decode(hash)?))),
            _ => Ok(None),
        }
    }

    /// Waits until both sinks have the chain's head.
    pub async fn caught_up(&self, limit: Duration) -> Res<Duration> {
        let start = Instant::now();
        let head = self.head().await?;
        loop {
            let tips = (self.timescale_tip().await?, self.redis_tip().await?);
            if tips.0.as_ref() == Some(&head) && tips.1.as_ref() == Some(&head) {
                return Ok(start.elapsed());
            }
            if start.elapsed() > limit {
                return Err(
                    format!("behind after {limit:?}: head {head:?}, sinks {tips:?}").into(),
                );
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    async fn expected(&self) -> Res<BTreeSet<Key>> {
        let filter = Filter::new()
            .address(self.contracts.clone())
            .from_block(1)
            .to_block(self.head().await?.0);
        let logs = self.escrow.contract.provider().get_logs(&filter).await?;
        logs.iter()
            .map(|log| {
                Ok((
                    log.block_number.ok_or("log without a block")?,
                    u32::try_from(log.log_index.ok_or("log without an index")?)?,
                    log.block_hash.ok_or("log without a hash")?.to_vec(),
                    log.transaction_hash.ok_or("log without a tx")?.to_vec(),
                    log.address().to_vec(),
                ))
            })
            .collect()
    }

    async fn timescale_events(&self) -> Res<Vec<Key>> {
        let rows = sqlx::query(
            "SELECT e.block_number, e.event_index, b.hash, e.tx, e.emitter FROM chain_events e
             LEFT JOIN chain_blocks b ON b.chain = e.chain AND b.number = e.block_number
             WHERE e.chain = $1",
        )
        .bind(&self.chain)
        .fetch_all(&self.pool)
        .await?;
        rows.iter()
            .map(|row| {
                Ok((
                    row.try_get::<i64, _>(0)?.unsigned_abs(),
                    row.try_get::<i32, _>(1)?.unsigned_abs(),
                    row.try_get::<Option<Vec<u8>>, _>(2)?.unwrap_or_default(),
                    row.try_get(3)?,
                    row.try_get(4)?,
                ))
            })
            .collect()
    }

    async fn redis_events(&self) -> Res<Vec<Key>> {
        let mut redis = self.redis.clone();
        let hashes: BTreeMap<String, String> = redis.hgetall(self.key("hash")).await?;
        let events: BTreeMap<String, String> = redis.hgetall(self.key("events")).await?;
        let mut keys = Vec::new();
        for (number, body) in events {
            let hash = hex::decode(hashes.get(&number).ok_or("events without a block")?)?;
            let body: Vec<serde_json::Value> = serde_json::from_str(&body)?;
            for event in body {
                let bytes = |name: &str| hex::decode(event[name].as_str().unwrap_or_default());
                let index = event["index"].as_u64().ok_or("no index")?;
                keys.push((
                    number.parse()?,
                    u32::try_from(index)?,
                    hash.clone(),
                    bytes("tx")?,
                    bytes("emitter")?,
                ));
            }
        }
        Ok(keys)
    }

    /// Number of intents whose status differs from the contract's, in either sink.
    async fn wrong_intents(&self) -> Res<(usize, usize)> {
        let mut book = IntentBook::new(0, 0);
        book.sync(&self.escrow).await?;
        let rows: Vec<(Vec<u8>, String)> =
            sqlx::query_as("SELECT intent_id, last_event FROM intents WHERE origin_chain = $1")
                .bind(&self.chain)
                .fetch_all(&self.pool)
                .await?;
        let stored: BTreeMap<_, _> = rows.into_iter().collect();
        let mut redis = self.redis.clone();
        let mut wrong = stored.len().abs_diff(book.intents.len());
        // Intents that only exist on a fork must be gone from Redis too.
        let pattern = format!("{}:intent:*", self.prefix);
        let mut in_redis = 0usize;
        let mut cursor = 0u64;
        loop {
            let (next, keys): (u64, Vec<String>) = redis::cmd("SCAN")
                .arg(cursor)
                .arg("MATCH")
                .arg(&pattern)
                .arg("COUNT")
                .arg(1_000)
                .query_async(&mut redis)
                .await?;
            in_redis += keys.len();
            cursor = next;
            if cursor == 0 {
                break;
            }
        }
        wrong += in_redis.abs_diff(book.intents.len());
        for (id, intent) in &book.intents {
            // The book is built from events. Ask the contract itself too.
            let status = self.escrow.state(*id).await?.0;
            let sql = stored.get(&id.to_vec()).and_then(|kind| status_of(kind));
            let key = format!("{}:intent:{}", self.prefix, hex::encode(id));
            let events: Vec<String> = redis.hvals(key).await?;
            let mut last = None;
            for event in events {
                let event: serde_json::Value = serde_json::from_str(&event)?;
                let at = (event["block"].as_u64(), event["index"].as_u64());
                last = last.max(Some((at, event["kind"].as_str().unwrap_or("").to_owned())));
            }
            let cached = last.and_then(|(_, kind)| status_of(&kind));
            if status != intent.status || sql != Some(status) || cached != Some(status) {
                wrong += 1;
            }
        }
        Ok((book.intents.len(), wrong))
    }

    /// Compares everything. Call it when the chain is quiet and the sinks have caught up.
    pub async fn audit(&self) -> Res<Audit> {
        let expected = self.expected().await?;
        let compare = |stored: Vec<Key>| {
            let set: BTreeSet<Key> = stored.iter().cloned().collect();
            let positions: BTreeSet<_> = stored.iter().map(|k| (k.0, k.1)).collect();
            (
                expected.difference(&set).count(),
                set.difference(&expected).count(),
                stored.len() - positions.len(),
            )
        };
        let sql = compare(self.timescale_events().await?);
        let cached = compare(self.redis_events().await?);
        let (intents, wrong_intents) = self.wrong_intents().await?;
        let broken_links: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM (
                 SELECT prev_number, lag(number) OVER (ORDER BY number) AS before
                 FROM chain_blocks WHERE chain = $1) b
             WHERE prev_number IS DISTINCT FROM before",
        )
        .bind(&self.chain)
        .fetch_one(&self.pool)
        .await?;
        Ok(Audit {
            events: expected.len(),
            intents,
            differences: Differences {
                timescale_missing: sql.0,
                timescale_extra: sql.1,
                timescale_duplicates: sql.2,
                redis_missing: cached.0,
                redis_extra: cached.1 + cached.2,
                wrong_intents,
                broken_links,
                open_gaps: self.gaps().await?,
            },
        })
    }

    /// Sinks that wait for missing blocks.
    pub async fn gaps(&self) -> Res<usize> {
        let sql: Option<i64> =
            sqlx::query_scalar("SELECT gap_offset FROM chain_cursors WHERE chain = $1")
                .bind(&self.chain)
                .fetch_one(&self.pool)
                .await?;
        let mut redis = self.redis.clone();
        let cached: Option<String> = redis.hget(self.key("chain"), "gap").await?;
        Ok(usize::from(sql.is_some()) + usize::from(cached.is_some_and(|g| !g.is_empty())))
    }

    /// Hash of all stored data except wall-clock times. `blocks` includes the block table, which
    /// depends on how the chain was read: a backfill leaves out empty blocks.
    pub async fn timescale_state(&self, blocks: bool) -> Res<String> {
        let events: Option<String> = sqlx::query_scalar(
            "SELECT md5(string_agg(md5(concat_ws('|', block_number, event_index, block_time, tx, emitter,
                 kind, intent_id, account, data)), '' ORDER BY block_number, event_index))
             FROM chain_events WHERE chain = $1",
        )
        .bind(&self.chain)
        .fetch_one(&self.pool)
        .await?;
        let mut state = events.unwrap_or_default();
        if blocks {
            let blocks: Option<String> = sqlx::query_scalar(
                "SELECT md5(string_agg(md5(concat_ws('|', number, hash, prev_number, block_time, events)),
                     '' ORDER BY number)) FROM chain_blocks WHERE chain = $1",
            )
            .bind(&self.chain)
            .fetch_one(&self.pool)
            .await?;
            state.push_str(&blocks.unwrap_or_default());
        }
        Ok(state)
    }

    /// All keys of the stream with their contents, except the write times.
    pub async fn redis_state(&self) -> Res<BTreeMap<String, BTreeMap<String, String>>> {
        let mut redis = self.redis.clone();
        let keys: Vec<String> = redis.keys(format!("{}:*", self.prefix)).await?;
        let mut state = BTreeMap::new();
        for key in keys {
            if key == self.key("written") || key == self.key("blocks") {
                continue; // The block set has the same members as `hash`.
            }
            let content: BTreeMap<String, String> = redis.hgetall(&key).await?;
            state.insert(key, content);
        }
        Ok(state)
    }

    pub async fn clear_redis(&self) -> Res<()> {
        let mut redis = self.redis.clone();
        let keys: Vec<String> = redis.keys(format!("{}:*", self.prefix)).await?;
        for chunk in keys.chunks(1_000) {
            let _: u64 = redis.del(chunk).await?;
        }
        Ok(())
    }

    /// Milliseconds from `mined` (Unix time by block) to the commit in TimescaleDB and Redis.
    pub async fn latencies(&self, mined: &BTreeMap<u64, u64>) -> Res<(Vec<u64>, Vec<u64>)> {
        let rows: Vec<(i64, i64)> = sqlx::query_as(
            "SELECT number, (extract(epoch FROM pg_xact_commit_timestamp(xmin)) * 1000)::bigint
             FROM chain_blocks WHERE chain = $1",
        )
        .bind(&self.chain)
        .fetch_all(&self.pool)
        .await?;
        let mut redis = self.redis.clone();
        let written: BTreeMap<u64, u64> = redis.hgetall(self.key("written")).await?;
        let committed: BTreeMap<u64, u64> = rows
            .into_iter()
            .map(|(n, at)| (n.unsigned_abs(), at.unsigned_abs()))
            .collect();
        let delays = |times: &BTreeMap<u64, u64>| -> Res<Vec<u64>> {
            let mut delays = Vec::new();
            for (number, start) in mined {
                let end = times.get(number).ok_or("a block is missing")?;
                delays.push(end.saturating_sub(*start));
            }
            delays.sort_unstable();
            Ok(delays)
        };
        Ok((delays(&committed)?, delays(&written)?))
    }
}
