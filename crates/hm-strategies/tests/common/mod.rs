//! The recorded market and its logs (scripts/record-market.py).
#![allow(clippy::unwrap_used, dead_code)]

use alloy::primitives::{Address, U256, uint};
use hm_evm_sim::v3::{MAX_TICK, Pool, Tick};
use hm_normalizer::{Update, from_log};
use hm_strategies::arbitrage::Search;
use hm_strategies::market::{Market, State};
use serde_json::Value;

pub const LOGS: &str = include_str!("../../fixtures/logs.jsonl");

fn number<T: std::str::FromStr>(value: &Value) -> T {
    value.as_str().unwrap().parse().ok().unwrap()
}

fn small(value: &Value) -> i32 {
    i32::try_from(value.as_i64().unwrap()).unwrap()
}

pub fn pools(when: &str) -> (Vec<(Address, State)>, u64) {
    let file: Value = serde_json::from_str(include_str!("../../fixtures/market.json")).unwrap();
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

pub fn market() -> Market {
    let (pools, block) = pools("before");
    Market::new(pools, block)
}

pub fn updates() -> Vec<Update> {
    LOGS.lines()
        .filter_map(|line| from_log(line.as_bytes()).unwrap())
        .collect()
}

pub const SEARCH: Search = Search {
    base_is_token0: true,
    min_input: uint!(1_000_000_U256),          // 1 USDC
    max_input: uint!(50_000_000_000_000_U256), // 50M USDC
    min_profit: U256::ONE,
};
