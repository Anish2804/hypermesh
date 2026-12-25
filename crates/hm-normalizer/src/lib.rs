//! `hm-normalizer`: turns raw log messages of an EVM node into fixed-size pool updates.
//!
//! Parsing borrows from the message and allocates nothing, so it can run on the hot path.
#![deny(clippy::float_arithmetic)]

use std::fmt;

use alloy::hex;
use alloy::primitives::{Address, B256, U256};
use alloy::sol_types::SolEvent;
use serde::Deserialize;
use serde::de::{Error as _, SeqAccess, Visitor};

/// The events of Uniswap v2 pairs and v3 pools that change their state.
pub mod abi {
    alloy::sol! {
        event Sync(uint112 reserve0, uint112 reserve1);
        event Swap(address indexed sender, address indexed recipient, int256 amount0, int256 amount1, uint160 sqrtPriceX96, uint128 liquidity, int24 tick);
        event Mint(address sender, address indexed owner, int24 indexed tickLower, int24 indexed tickUpper, uint128 amount, uint256 amount0, uint256 amount1);
        event Burn(address indexed owner, int24 indexed tickLower, int24 indexed tickUpper, uint128 amount, uint256 amount0, uint256 amount1);
    }
}

/// A message that isn't a well-formed log.
#[derive(Debug, thiserror::Error)]
pub enum NormalizeError {
    /// Not JSON, or a field is missing.
    #[error("log message: {0}")]
    Json(#[from] serde_json::Error),
    /// A field has the wrong size or isn't hex.
    #[error("log message: bad {0}")]
    Field(&'static str),
}

/// What changed in a pool.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Change {
    /// v2: the reserves now.
    Reserves(u128, u128),
    /// v3: the state after a swap.
    Price {
        /// Square root of the price as Q96.
        sqrt_price: U256,
        /// Liquidity in range.
        liquidity: u128,
        /// Current tick.
        tick: i32,
    },
    /// v3: liquidity added to a range, or removed if negative.
    Liquidity {
        /// Lower tick.
        lower: i32,
        /// Upper tick.
        upper: i32,
        /// Change.
        delta: i128,
    },
}

/// One pool update.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Update {
    /// Block number.
    pub block: u64,
    /// Position of the log in the block.
    pub log_index: u32,
    /// The pool.
    pub pool: Address,
    /// The node took this log back in a reorg.
    pub removed: bool,
    /// What it did.
    pub change: Change,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawLog<'a> {
    address: &'a str,
    topics: Topics<'a>,
    data: &'a str,
    block_number: &'a str,
    log_index: &'a str,
    #[serde(default)]
    removed: bool,
}

#[derive(Deserialize)]
struct Notification<'a> {
    #[serde(borrow)]
    params: Params<'a>,
}

#[derive(Deserialize)]
struct Params<'a> {
    #[serde(borrow)]
    result: RawLog<'a>,
}

/// Up to four topics, without a heap allocation.
#[derive(Default)]
struct Topics<'a>([&'a str; 4]);

impl<'de: 'a, 'a> Deserialize<'de> for Topics<'a> {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct Items;
        impl<'de> Visitor<'de> for Items {
            type Value = Topics<'de>;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("up to four topics")
            }
            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                let mut topics = Topics::default();
                let mut count = 0;
                while let Some(topic) = seq.next_element()? {
                    *topics
                        .0
                        .get_mut(count)
                        .ok_or_else(|| A::Error::custom("more than four topics"))? = topic;
                    count += 1;
                }
                Ok(topics)
            }
        }
        d.deserialize_seq(Items)
    }
}

fn bytes<const N: usize>(text: &str, field: &'static str) -> Result<[u8; N], NormalizeError> {
    let mut out = [0; N];
    let digits = text
        .strip_prefix("0x")
        .ok_or(NormalizeError::Field(field))?;
    hex::decode_to_slice(digits, &mut out).map_err(|_| NormalizeError::Field(field))?;
    Ok(out)
}

fn number(text: &str, field: &'static str) -> Result<u64, NormalizeError> {
    text.strip_prefix("0x")
        .and_then(|digits| u64::from_str_radix(digits, 16).ok())
        .ok_or(NormalizeError::Field(field))
}

fn unsigned(word: &[u8; 32]) -> Result<u128, NormalizeError> {
    let (high, low) = word.split_at(16);
    if high != [0; 16] {
        return Err(NormalizeError::Field("uint128"));
    }
    Ok(low.iter().fold(0, |n, b| n << 8 | u128::from(*b)))
}

fn tick(word: &[u8; 32]) -> Result<i32, NormalizeError> {
    let value = i32::from_be_bytes([word[28], word[29], word[30], word[31]]);
    let fill = if value < 0 { 0xff } else { 0 };
    if word[..28].iter().any(|b| *b != fill) || !(-(1 << 23)..1 << 23).contains(&value) {
        return Err(NormalizeError::Field("int24"));
    }
    Ok(value)
}

/// The words of `data`, which must have exactly that many.
fn words<const N: usize>(data: &str) -> Result<[[u8; 32]; N], NormalizeError> {
    let digits = data.strip_prefix("0x").unwrap_or_default();
    if digits.len() != N * 64 {
        return Err(NormalizeError::Field("data length"));
    }
    let mut out = [[0; 32]; N];
    hex::decode_to_slice(digits, out.as_flattened_mut())
        .map_err(|_| NormalizeError::Field("data"))?;
    Ok(out)
}

fn change(log: &RawLog<'_>) -> Result<Option<Change>, NormalizeError> {
    let [topic, _, lower, upper] = log.topics.0;
    if topic.is_empty() {
        return Ok(None); // Anonymous event.
    }
    let topic = B256::from(bytes::<32>(topic, "topic")?);
    let liquidity = |amount: &[u8; 32], add: bool| {
        let amount =
            i128::try_from(unsigned(amount)?).map_err(|_| NormalizeError::Field("liquidity"))?;
        Ok(Some(Change::Liquidity {
            lower: tick(&bytes(lower, "topic")?)?,
            upper: tick(&bytes(upper, "topic")?)?,
            delta: if add { amount } else { -amount },
        }))
    };
    if topic == abi::Swap::SIGNATURE_HASH {
        let [_, _, price, in_range, current] = words(log.data)?;
        Ok(Some(Change::Price {
            sqrt_price: U256::from_be_bytes(price),
            liquidity: unsigned(&in_range)?,
            tick: tick(&current)?,
        }))
    } else if topic == abi::Sync::SIGNATURE_HASH {
        let [reserve0, reserve1] = words(log.data)?;
        Ok(Some(Change::Reserves(
            unsigned(&reserve0)?,
            unsigned(&reserve1)?,
        )))
    } else if topic == abi::Mint::SIGNATURE_HASH {
        let [_, amount, _, _] = words(log.data)?;
        liquidity(&amount, true)
    } else if topic == abi::Burn::SIGNATURE_HASH {
        let [amount, _, _] = words(log.data)?;
        liquidity(&amount, false)
    } else {
        Ok(None)
    }
}

fn update(log: &RawLog<'_>) -> Result<Option<Update>, NormalizeError> {
    let Some(change) = change(log)? else {
        return Ok(None);
    };
    Ok(Some(Update {
        block: number(log.block_number, "block number")?,
        log_index: u32::try_from(number(log.log_index, "log index")?)
            .map_err(|_| NormalizeError::Field("log index"))?,
        pool: Address::from(bytes::<20>(log.address, "address")?),
        removed: log.removed,
        change,
    }))
}

/// Reads a log object as in an `eth_getLogs` reply. `None` if it doesn't change a pool.
pub fn from_log(message: &[u8]) -> Result<Option<Update>, NormalizeError> {
    update(&serde_json::from_slice(message)?)
}

/// Reads an `eth_subscription` notification of a `logs` subscription.
pub fn from_notification(message: &[u8]) -> Result<Option<Update>, NormalizeError> {
    update(
        &serde_json::from_slice::<Notification<'_>>(message)?
            .params
            .result,
    )
}
