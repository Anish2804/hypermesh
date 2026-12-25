//! Latency from a raw log message to a decision, on 100 real mainnet blocks of logs.
//!
//! The data is in memory already: no network, no queue. Prints JSON, one entry per run, so that the
//! spread between runs is visible. Usage: `cargo bench -p hm-strategies` (about 10 s).
#![allow(clippy::unwrap_used, missing_docs)]

#[path = "../tests/common/mod.rs"]
mod common;

use std::hint::black_box;
use std::time::Instant;

use common::{LOGS, SEARCH, market};
use hm_normalizer::from_log;
use hm_strategies::market::Applied;
use serde_json::json;

const RUNS: usize = 5;
/// Passes over the recording per run. The first one warms up and isn't counted.
const PASSES: usize = 40;

fn summary(mut nanos: Vec<u64>) -> serde_json::Value {
    nanos.sort_unstable();
    let at = |per_mille: usize| nanos[(nanos.len() - 1) * per_mille / 1000];
    json!({"samples": nanos.len(), "p50": at(500), "p99": at(990), "p999": at(999), "max": at(1000)})
}

fn nanos(since: Instant) -> u64 {
    u64::try_from(since.elapsed().as_nanos()).unwrap()
}

fn main() {
    let lines: Vec<&[u8]> = LOGS.lines().map(str::as_bytes).collect();
    let runs: Vec<_> = (0..RUNS)
        .map(|_| {
            let (mut normalize, mut decide) = (vec![], vec![]);
            for pass in 0..PASSES {
                let mut market = market();
                for line in &lines {
                    let start = Instant::now();
                    let update = from_log(black_box(line)).unwrap();
                    let normalized = nanos(start);
                    let Some(update) = update else { continue };
                    let Applied::Changed(pool) = market.apply(&update) else {
                        continue;
                    };
                    black_box(SEARCH.after_change(&market, pool));
                    let decided = nanos(start);
                    if pass > 0 {
                        normalize.push(normalized);
                        decide.push(decided);
                    }
                }
            }
            let start = Instant::now();
            for _ in 0..PASSES {
                for line in &lines {
                    let _ = black_box(from_log(black_box(line)));
                }
            }
            let messages = u64::try_from(PASSES * lines.len()).unwrap();
            json!({
                "normalizeNanos": summary(normalize),
                "logToDecisionNanos": summary(decide),
                "normalizedPerSecond": messages * 1_000_000_000 / nanos(start),
            })
        })
        .collect();
    println!("{}", serde_json::to_string_pretty(&runs).unwrap());
}
