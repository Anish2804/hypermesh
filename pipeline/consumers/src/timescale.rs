//! TimescaleDB sink: the full history of every stream.

use std::collections::BTreeMap;

use hm_stream::link::{Applied, Hash, parts};
use hm_stream::proto::{Block, BlockRef, chain_record::Kind};
use hm_stream::view::{EventView, view};
use sqlx::postgres::PgPoolOptions;
use sqlx::{PgConnection, PgPool};

use crate::{Bad, Item, Result, Sink, Written};

/// Writes to one database.
#[derive(Debug, Clone)]
pub struct Timescale {
    pool: PgPool,
}

impl Timescale {
    /// Connects and applies the migrations.
    pub async fn connect(url: &str) -> Result<Self> {
        let pool = PgPoolOptions::new().max_connections(8).connect(url).await?;
        sqlx::migrate!("../migrations").run(&pool).await?;
        Ok(Self { pool })
    }

    /// The connection pool.
    pub fn pool(&self) -> &PgPool {
        &self.pool
    }
}

/// Message numbers are below 2^53 (`wire::decode`).
fn sql(number: u64) -> i64 {
    i64::try_from(number).unwrap_or(i64::MAX)
}

/// The effect of a batch, collected in memory and written at the end.
struct Plan<'a> {
    db: &'a mut PgConnection,
    chain: &'a str,
    /// Newest stored block.
    stored_tip: Option<u64>,
    /// Stored blocks from here on are removed.
    remove_from: Option<u64>,
    blocks: BTreeMap<u64, &'a Block>,
}

impl<'a> Plan<'a> {
    /// Hash of the canonical block at `number`, as of the messages applied so far.
    async fn held(&mut self, number: u64) -> Result<Option<Hash>> {
        if let Some(block) = self.blocks.get(&number) {
            return Ok(block.id.as_ref().map(|id| parts(id).1));
        }
        let gone = self.remove_from.is_some_and(|from| number >= from);
        if gone || self.stored_tip.is_none_or(|tip| number > tip) {
            return Ok(None);
        }
        let hash: Option<Vec<u8>> =
            sqlx::query_scalar("SELECT hash FROM chain_blocks WHERE chain = $1 AND number = $2")
                .bind(self.chain)
                .bind(sql(number))
                .fetch_optional(&mut *self.db)
                .await?;
        Ok(hash.and_then(|h| h.try_into().ok()))
    }

    async fn holds(&mut self, block: &BlockRef) -> Result<bool> {
        let (number, hash) = parts(block);
        Ok(self.held(number).await? == Some(hash))
    }

    fn truncate(&mut self, from: u64) {
        self.blocks.split_off(&from);
        if self.stored_tip.is_some_and(|tip| tip >= from) {
            self.remove_from = Some(self.remove_from.map_or(from, |old| old.min(from)));
        }
    }

    /// The link rule (`hm_stream::link`), on the whole history.
    async fn apply(&mut self, kind: &'a Kind) -> Result<Applied> {
        match kind {
            Kind::Block(block) => {
                let Some(id) = &block.id else {
                    return Ok(Applied::Gap);
                };
                if self.holds(id).await? {
                    return Ok(Applied::Duplicate);
                }
                match &block.prev {
                    None => self.truncate(0),
                    Some(prev) if self.holds(prev).await? => self.truncate(prev.number + 1),
                    Some(_) => return Ok(Applied::Gap),
                }
                self.blocks.insert(id.number, block);
            }
            Kind::Rollback(rollback) => match &rollback.to {
                None => self.truncate(0),
                Some(to) if self.holds(to).await? => self.truncate(to.number + 1),
                Some(_) => return Ok(Applied::Gap),
            },
        }
        Ok(Applied::Changed)
    }

    async fn write(self) -> Result<()> {
        if let Some(from) = self.remove_from {
            for statement in [
                "DELETE FROM chain_events WHERE chain = $1 AND block_number >= $2",
                "DELETE FROM chain_blocks WHERE chain = $1 AND number >= $2",
            ] {
                sqlx::query(statement)
                    .bind(self.chain)
                    .bind(sql(from))
                    .execute(&mut *self.db)
                    .await?;
            }
        }
        if self.blocks.is_empty() {
            return Ok(());
        }
        let blocks: Vec<&Block> = self.blocks.into_values().collect();
        write_blocks(self.db, self.chain, &blocks).await?;
        write_events(self.db, self.chain, &blocks).await
    }
}

fn number(block: &Block) -> i64 {
    sql(block.id.as_ref().map_or(0, |id| id.number))
}

async fn write_blocks(db: &mut PgConnection, chain: &str, blocks: &[&Block]) -> Result<()> {
    let hashes: Vec<&[u8]> = blocks
        .iter()
        .map(|b| b.id.as_ref().map_or(&[][..], |id| &id.hash))
        .collect();
    let previous: Vec<Option<i64>> = blocks
        .iter()
        .map(|b| b.prev.as_ref().map(|p| sql(p.number)))
        .collect();
    let counts: Vec<i32> = blocks
        .iter()
        .map(|b| i32::try_from(b.events.len()).unwrap_or(i32::MAX))
        .collect();
    sqlx::query(
        "INSERT INTO chain_blocks (chain, number, hash, prev_number, block_time, events)
         SELECT $1, n, h, p, timestamptz 'epoch' + t * interval '1 millisecond', e
         FROM unnest($2::bigint[], $3::bytea[], $4::bigint[], $5::bigint[], $6::int[]) AS u(n, h, p, t, e)",
    )
    .bind(chain)
    .bind(blocks.iter().map(|b| number(b)).collect::<Vec<_>>())
    .bind(hashes)
    .bind(previous)
    .bind(blocks.iter().map(|b| sql(b.timestamp_ms)).collect::<Vec<_>>())
    .bind(counts)
    .execute(db)
    .await?;
    Ok(())
}

#[derive(Default)]
struct Rows<'a> {
    block: Vec<i64>,
    index: Vec<i32>,
    time: Vec<i64>,
    observed: Vec<i64>,
    tx: Vec<&'a [u8]>,
    emitter: Vec<&'a [u8]>,
    kind: Vec<&'static str>,
    intent: Vec<Option<Vec<u8>>>,
    account: Vec<Option<Vec<u8>>>,
    data: Vec<String>,
}

async fn write_events(db: &mut PgConnection, chain: &str, blocks: &[&Block]) -> Result<()> {
    let mut rows = Rows::default();
    for block in blocks {
        for event in &block.events {
            let Some(EventView {
                kind,
                intent_id,
                account,
                data,
            }) = view(event)
            else {
                continue; // `wire::decode` rejects events without a body.
            };
            rows.block.push(number(block));
            rows.index
                .push(i32::try_from(event.index).unwrap_or(i32::MAX));
            rows.time.push(sql(block.timestamp_ms));
            rows.observed.push(sql(block.observed_at_ms));
            rows.tx.push(&event.tx);
            rows.emitter.push(&event.emitter);
            rows.kind.push(kind);
            rows.intent.push(intent_id);
            rows.account.push(account);
            rows.data.push(data.to_string());
        }
    }
    if rows.block.is_empty() {
        return Ok(());
    }
    sqlx::query(
        "INSERT INTO chain_events (chain, block_number, event_index, block_time, observed_at, tx,
                                   emitter, kind, intent_id, account, data)
         SELECT $1, b, i, timestamptz 'epoch' + t * interval '1 millisecond',
                timestamptz 'epoch' + o * interval '1 millisecond', x, m, k, n, a, d::jsonb
         FROM unnest($2::bigint[], $3::int[], $4::bigint[], $5::bigint[], $6::bytea[], $7::bytea[],
                     $8::text[], $9::bytea[], $10::bytea[], $11::text[]) AS u(b, i, t, o, x, m, k, n, a, d)",
    )
    .bind(chain)
    .bind(rows.block)
    .bind(rows.index)
    .bind(rows.time)
    .bind(rows.observed)
    .bind(rows.tx)
    .bind(rows.emitter)
    .bind(rows.kind)
    .bind(rows.intent)
    .bind(rows.account)
    .bind(rows.data)
    .execute(db)
    .await?;
    Ok(())
}

async fn dead_letter(db: &mut PgConnection, topic: &str, offset: i64, bad: &Bad) -> Result<()> {
    sqlx::query(
        "INSERT INTO dead_letters (topic, msg_offset, error, payload) VALUES ($1, $2, $3, $4)
         ON CONFLICT DO NOTHING",
    )
    .bind(topic)
    .bind(offset)
    .bind(&bad.error)
    .bind(&bad.payload)
    .execute(db)
    .await?;
    Ok(())
}

impl Sink for Timescale {
    const NAME: &'static str = "timescale";

    async fn position(&mut self, chain: &str) -> Result<i64> {
        sqlx::query(
            "INSERT INTO chain_cursors (chain, next_offset) VALUES ($1, 0) ON CONFLICT DO NOTHING",
        )
        .bind(chain)
        .execute(&self.pool)
        .await?;
        let query = "SELECT next_offset FROM chain_cursors WHERE chain = $1";
        Ok(sqlx::query_scalar(query)
            .bind(chain)
            .fetch_one(&self.pool)
            .await?)
    }

    async fn write(
        &mut self,
        topic: &str,
        chain: &str,
        expected: i64,
        items: &[Item],
    ) -> Result<Written> {
        let mut tx = self.pool.begin().await?;
        // The lock makes a second sink process wait here, and then find the position moved.
        let cursor: Option<(i64, Option<i64>)> = sqlx::query_as(
            "SELECT next_offset, gap_offset FROM chain_cursors WHERE chain = $1 FOR UPDATE",
        )
        .bind(chain)
        .fetch_optional(&mut *tx)
        .await?;
        let Some((position, mut gap)) = cursor.filter(|(position, _)| *position == expected) else {
            return Ok(Written::Moved);
        };
        let tip: Option<i64> =
            sqlx::query_scalar("SELECT max(number) FROM chain_blocks WHERE chain = $1")
                .bind(chain)
                .fetch_one(&mut *tx)
                .await?;
        for item in items {
            if let Err(bad) = &item.content {
                dead_letter(&mut tx, topic, item.offset, bad).await?;
            }
        }
        let mut plan = Plan {
            db: &mut tx,
            chain,
            stored_tip: tip.map(i64::unsigned_abs),
            remove_from: None,
            blocks: BTreeMap::new(),
        };
        for item in items {
            let Some(kind) = item.content.as_ref().ok().and_then(|r| r.kind.as_ref()) else {
                continue;
            };
            match plan.apply(kind).await? {
                Applied::Changed => gap = None,
                Applied::Duplicate => {}
                Applied::Gap => gap = gap.or(Some(item.offset)),
            }
        }
        plan.write().await?;
        sqlx::query(
            "UPDATE chain_cursors SET next_offset = $2, gap_offset = $3, updated_at = now()
             WHERE chain = $1",
        )
        .bind(chain)
        .bind(items.last().map_or(position, |i| i.offset + 1))
        .bind(gap)
        .execute(&mut *tx)
        .await?;
        tx.commit().await?;
        Ok(Written::Done { gap: gap.is_some() })
    }
}
