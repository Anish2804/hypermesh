//! Replays 100 real mainnet blocks of WETH/USDC pool logs (scripts/record-market.py).
#![allow(clippy::unwrap_used)]

use alloy::primitives::{Address, U256, uint};
use hm_evm_sim::v3::{MAX_TICK, Pool, Tick};
use hm_normalizer::{Update, from_log};
use hm_strategies::arbitrage::Search;
use hm_strategies::market::{Applied, Market, State};
use serde_json::Value;

const LOGS: &str = include_str!("../fixtures/logs.jsonl");

fn number<T: std::str::FromStr>(value: &Value) -> T {
    value.as_str().unwrap().parse().ok().unwrap()
}

fn small(value: &Value) -> i32 {
    i32::try_from(value.as_i64().unwrap()).unwrap()
}

fn pools(when: &str) -> (Vec<(Address, State)>, u64) {
    let file: Value = serde_json::from_str(include_str!("../fixtures/market.json")).unwrap();
    let pool = |p: &Value| {
        let state = if p["reserve0"].is_string() {
            State::V2(number(&p["reserve0"]), number(&p["reserve1"]))
        } else {
            let tick = |t: &Value| Tick {
                index: small(&t[0]),
                net: number(&t[1]),
                gross: number(&t[2]),
            };
            State::V3(Pool {
                fee: small(&p["fee"]).cast_unsigned(),
                spacing: small(&p["tickSpacing"]),
                sqrt_price: number(&p["sqrtPrice"]),
                tick: small(&p["tick"]),
                liquidity: number(&p["liquidity"]),
                ticks: p["ticks"].as_array().unwrap().iter().map(tick).collect(),
                known: (-MAX_TICK, MAX_TICK),
            })
        };
        (number(&p["address"]), state)
    };
    let list = file[when].as_array().unwrap().iter().map(pool).collect();
    (list, file["firstBlock"].as_u64().unwrap() - 1)
}

fn market() -> Market {
    let (pools, block) = pools("before");
    Market::new(pools, block)
}

fn updates() -> Vec<Update> {
    LOGS.lines()
        .filter_map(|line| from_log(line.as_bytes()).unwrap())
        .collect()
}

#[test]
fn logs_lead_to_the_state_on_the_chain() {
    let mut market = market();
    let mut changed = 0;
    for update in updates() {
        match market.apply(&update) {
            Applied::Changed(_) => changed += 1,
            other => panic!("{other:?}: {update:?}"),
        }
        assert_eq!(market.apply(&update), Applied::Ignored, "applied twice");
    }
    let (expected, _) = pools("after");
    for ((address, state), (_, expected)) in market.pools().iter().zip(&expected) {
        assert!(state == expected, "{address} differs");
    }
    assert!(changed > 900, "{changed}");
}

#[test]
fn reorgs_and_impossible_updates_ask_for_a_reload() {
    let mut market = market();
    let mut update = updates()[0];
    update.removed = true;
    assert_eq!(market.apply(&update), Applied::Reload);
    update.removed = false;
    update.pool = Address::ZERO;
    assert_eq!(market.apply(&update), Applied::Ignored);
}

const SEARCH: Search = Search {
    base_is_token0: true,
    min_input: uint!(1_000_000_U256),          // 1 USDC
    max_input: uint!(50_000_000_000_000_U256), // 50M USDC
    min_profit: U256::ONE,
};

/// Best profit over eight sizes per power of two, on every pair of pools that includes `changed`.
fn brute_force(market: &Market, changed: usize) -> U256 {
    let mut best = U256::ZERO;
    for other in (0..market.pools().len()).filter(|o| *o != changed) {
        for (buy, sell) in [(changed, other), (other, changed)] {
            let mut size = SEARCH.min_input;
            while size < SEARCH.max_input {
                best = best.max(SEARCH.profit(market, buy, sell, size).unwrap_or_default());
                size += size / U256::from(8);
            }
        }
    }
    best
}

#[derive(Debug, Default)]
struct Score {
    states: u32,
    both: u32,
    only_detector: u32,
    only_oracle: u32,
}

const THREADS: usize = 3;

/// Scores every state whose number has the remainder `part`.
fn score(part: usize) -> Score {
    let mut market = market();
    let mut score = Score::default();
    for (i, update) in updates().iter().enumerate() {
        let Applied::Changed(changed) = market.apply(update) else {
            continue;
        };
        if i % THREADS != part {
            continue;
        }
        score.states += 1;
        let oracle = brute_force(&market, changed);
        match (SEARCH.after_change(&market, changed), oracle.is_zero()) {
            (Some(o), false) => {
                score.both += 1;
                let again = SEARCH.profit(&market, o.buy, o.sell, o.amount_in);
                assert_eq!(again, Some(o.profit));
                // Never worse than brute force by more than a tenth of a percent.
                assert!(o.profit * uint!(1_000_U256) >= oracle * uint!(999_U256));
            }
            (Some(_), true) => score.only_detector += 1,
            (None, false) => score.only_oracle += 1,
            (None, true) => {}
        }
    }
    score
}

#[test]
fn detector_agrees_with_brute_force_on_real_blocks() {
    let scores: Vec<_> = std::thread::scope(|scope| {
        let threads: Vec<_> = (0..THREADS)
            .map(|n| scope.spawn(move || score(n)))
            .collect();
        threads.into_iter().map(|t| t.join().unwrap()).collect()
    });
    let sum = |field: fn(&Score) -> u32| scores.iter().map(field).sum::<u32>();
    let (states, both) = (sum(|s| s.states), sum(|s| s.both));
    let (extra, missed) = (sum(|s| s.only_detector), sum(|s| s.only_oracle));
    println!("{states} states: {both} opportunities, {extra} invented, {missed} missed");
    assert_eq!((extra, missed), (0, 0));
    assert!(states > 900 && both > 100);
}

/// Most states above exist only between two transactions of a block. Someone who sees finished blocks
/// can only act on the last one of each, so only those count as real opportunities.
#[test]
fn opportunities_left_at_the_end_of_real_blocks() {
    let mut market = market();
    let updates = updates();
    let mut profits = vec![];
    let mut blocks = 0;
    for (i, update) in updates.iter().enumerate() {
        market.apply(update);
        if updates
            .get(i + 1)
            .is_some_and(|next| next.block == update.block)
        {
            continue;
        }
        blocks += 1;
        let pools = 0..market.pools().len();
        let best = pools
            .filter_map(|p| SEARCH.after_change(&market, p))
            .max_by_key(|o| o.profit);
        if let Some(best) = best {
            profits.push(best.profit.to::<u64>());
        }
    }
    profits.sort_unstable();
    let over = |usdc: u64| profits.iter().filter(|p| **p >= usdc * 1_000_000).count();
    println!(
        "{blocks} blocks with changes: {} end with a profit before gas, {} of 0.10 or more, {} of $1, {} of $10; \
         largest {} (USDC, 6 decimals)",
        profits.len(),
        profits.iter().filter(|p| **p >= 100_000).count(),
        over(1),
        over(10),
        profits.last().copied().unwrap_or_default()
    );
}
