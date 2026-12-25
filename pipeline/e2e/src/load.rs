//! Load runs on SEED data: synthetic records, published before the sinks start, so that only the
//! sinks are measured.

use std::time::{Duration, Instant};

use hm_e2e::Res;
use hm_stream::kafka::{Kafka, PARTITION, TIMEOUT};
use hm_stream::proto::{
    Block, BlockRef, ChainRecord, Event, IntentClaimed, chain_record::Kind, event::Body,
};
use hm_stream::{now_ms, wire};
use rdkafka::producer::{FutureProducer, FutureRecord, Producer};
use sqlx::PgPool;

/// Stream name of the synthetic data.
pub const CHAIN: &str = "seed-load";
const PER_BLOCK: u64 = 100;

fn hash(number: u64) -> Vec<u8> {
    let mut hash = vec![0x5e; 32];
    hash[..8].copy_from_slice(&number.to_be_bytes());
    hash
}

/// Publishes `events` synthetic events, spread over a week that ends now.
pub async fn publish(kafka: &Kafka, schema: u32, events: u64) -> Res<u64> {
    kafka.create_topic(CHAIN).await?;
    let mut config = kafka.producer("unused");
    config.remove("transactional.id");
    let producer: FutureProducer = config.set("linger.ms", "5").create()?;
    let blocks = events / PER_BLOCK;
    let start = now_ms() - 7 * 86_400_000;
    let mut sends = Vec::new();
    for number in 1..=blocks {
        let block = Block {
            id: Some(BlockRef {
                number,
                hash: hash(number),
            }),
            prev: (number > 1).then(|| BlockRef {
                number: number - 1,
                hash: hash(number - 1),
            }),
            timestamp_ms: start + number * 7 * 86_400_000 / blocks,
            observed_at_ms: now_ms(),
            events: (0..PER_BLOCK)
                .map(|index| Event {
                    index: u32::try_from(index).unwrap_or(0),
                    tx: hash(number * PER_BLOCK + index),
                    emitter: vec![0x5e; 20],
                    body: Some(Body::IntentClaimed(IntentClaimed {
                        intent_id: hash(number * PER_BLOCK + index),
                        solver: vec![0x5e; 20],
                    })),
                })
                .collect(),
        };
        let record = ChainRecord {
            chain: CHAIN.into(),
            kind: Some(Kind::Block(block)),
        };
        let payload = wire::encode(schema, &record);
        let topic = kafka.topic(CHAIN);
        let message = FutureRecord::<(), _>::to(&topic)
            .partition(PARTITION)
            .payload(&payload);
        sends.push(producer.send_result(message).map_err(|(e, _)| e)?);
        if sends.len() == 1_000 {
            for send in sends.drain(..) {
                send.await?.map_err(|(e, _)| e)?;
            }
        }
    }
    for send in sends {
        send.await?.map_err(|(e, _)| e)?;
    }
    producer.flush(TIMEOUT)?;
    Ok(blocks * PER_BLOCK)
}

/// Waits for all `events` and returns events per second between the first and the last commit,
/// without the events of the first commit.
pub async fn timescale_rate(pool: &PgPool, events: u64) -> Res<u64> {
    let start = Instant::now();
    loop {
        let tip: Option<i64> =
            sqlx::query_scalar("SELECT max(number) FROM chain_blocks WHERE chain = $1")
                .bind(CHAIN)
                .fetch_one(pool)
                .await?;
        if tip.is_some_and(|tip| tip.unsigned_abs() * PER_BLOCK >= events) {
            break;
        }
        if start.elapsed() > Duration::from_secs(600) {
            return Err("the load run didn't finish".into());
        }
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    let rate: Option<f64> = sqlx::query_scalar(
        "SELECT (sum(events) FILTER (WHERE at > first)
                 / nullif(extract(epoch FROM max(at) - min(at)), 0))::float8
         FROM (SELECT events, at, min(at) OVER () AS first FROM
               (SELECT events, pg_xact_commit_timestamp(xmin) AS at FROM chain_blocks WHERE chain = $1) a) b",
    )
    .bind(CHAIN)
    .fetch_one(pool)
    .await?;
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    Ok(rate.ok_or("one commit only; use more events")? as u64)
}

/// Milliseconds of `runs` dashboard queries: events per hour and kind over the last week.
pub async fn dashboard(pool: &PgPool, runs: usize) -> Res<Vec<u64>> {
    sqlx::query("CALL refresh_continuous_aggregate('events_hourly', NULL, NULL)")
        .execute(pool)
        .await?;
    let mut micros = Vec::new();
    for _ in 0..runs {
        let start = Instant::now();
        let rows = sqlx::query(
            "SELECT hour, kind, events FROM events_hourly
             WHERE chain = $1 AND hour > now() - INTERVAL '7 days' ORDER BY hour",
        )
        .bind(CHAIN)
        .fetch_all(pool)
        .await?;
        if rows.len() < 100 {
            return Err("the dashboard query returned too little".into());
        }
        micros.push(u64::try_from(start.elapsed().as_micros())?);
    }
    micros.sort_unstable();
    Ok(micros)
}
