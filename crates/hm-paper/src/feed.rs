//! Live market data as events: Binance's public streams and the pool's state from an Ethereum node.
//! Read-only, without an account.

use alloy::primitives::{U256, U512};
use serde::Deserialize;
use serde_json::{Value, json};

use crate::log::{BINANCE, Event, Kind, UNISWAP};

/// Trades and book changes of ETHUSDC.
pub const STREAM: &str =
    "wss://data-stream.binance.vision/stream?streams=ethusdc@aggTrade/ethusdc@depth@100ms";
const SNAPSHOT: &str = "https://data-api.binance.vision/api/v3/depth?symbol=ETHUSDC&limit=1000";
/// Uniswap v3 USDC/WETH 0.05%, docs/specs/searcher.md.
const POOL: &str = "0x88e6A0c2dDD26FEEb64F039a2c41296FcB3f5640";
/// `slot0()` and `liquidity()`.
const SLOT0: &str = "0x3850c7bd";
const LIQUIDITY: &str = "0x1a686502";
const LAST: u32 = 1;

/// Why the feed stopped.
#[derive(Debug, thiserror::Error)]
pub enum FeedError {
    /// A message that isn't what the documentation says.
    #[error("unexpected data: {0}")]
    Data(String),
    /// Changes of the order book are missing, so it is wrong from now on.
    #[error("book updates {expected} to {got} are missing")]
    Gap {
        /// The update that should have come.
        expected: u64,
        /// The one that came.
        got: u64,
    },
    /// The request failed.
    #[error("request failed: {0}")]
    Http(#[from] reqwest::Error),
}

fn bad(what: impl std::fmt::Display) -> FeedError {
    FeedError::Data(what.to_string())
}

/// A decimal number in units of 1e-8, exactly.
pub fn decimal(text: &str) -> Result<i64, FeedError> {
    let (whole, rest) = text.split_once('.').unwrap_or((text, ""));
    let digits = |s: &str| s.bytes().all(|b| b.is_ascii_digit());
    if whole.is_empty() || rest.len() > 8 || !digits(whole) || !digits(rest) {
        return Err(bad(format!("number {text}")));
    }
    format!("{whole}{rest:0<8}").parse().map_err(bad)
}

/// A message of the combined stream.
#[derive(Debug, Deserialize)]
struct Message<'a> {
    #[serde(borrow)]
    data: Data<'a>,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "e")]
enum Data<'a> {
    #[serde(rename = "aggTrade")]
    Trade {
        #[serde(rename = "a")]
        id: u64,
        #[serde(rename = "p")]
        price: &'a str,
        #[serde(rename = "q")]
        qty: &'a str,
        #[serde(rename = "T")]
        time: i64,
        #[serde(rename = "m")]
        buyer_is_maker: bool,
    },
    #[serde(rename = "depthUpdate")]
    Depth(Diff),
}

/// Changes of the order book. Update ids `first` to `last`.
#[derive(Debug, Clone, Deserialize)]
struct Diff {
    #[serde(rename = "E")]
    time: i64,
    #[serde(rename = "U")]
    first: u64,
    #[serde(rename = "u")]
    last: u64,
    #[serde(rename = "b")]
    bids: Vec<[String; 2]>,
    #[serde(rename = "a")]
    asks: Vec<[String; 2]>,
}

/// The whole book at one update.
#[derive(Debug, Deserialize)]
pub struct Snapshot {
    #[serde(rename = "lastUpdateId")]
    last: u64,
    bids: Vec<[String; 2]>,
    asks: Vec<[String; 2]>,
}

/// Downloads the book.
pub async fn snapshot(client: &reqwest::Client) -> Result<Snapshot, FeedError> {
    let reply = client.get(SNAPSHOT).send().await?.error_for_status()?;
    Ok(reply.json().await?)
}

/// Turns Binance's messages into events. Changes that come before the snapshot wait for it, as Binance
/// documents under "How to manage a local order book correctly".
#[derive(Debug, Default)]
pub struct Binance {
    last: Option<u64>,
    waiting: Vec<Diff>,
}

impl Binance {
    /// Handles a message that arrived at `now`.
    pub fn message(&mut self, text: &str, now: i64) -> Result<Vec<Event>, FeedError> {
        let message: Message<'_> = serde_json::from_str(text).map_err(bad)?;
        match message.data {
            Data::Trade {
                id,
                price,
                qty,
                time,
                buyer_is_maker,
            } => Ok(vec![Event {
                ts: now,
                source_ts: nanos(time)?,
                price: decimal(price)?,
                qty: decimal(qty)?,
                seq: id,
                kind: Kind::Trade,
                side: u8::from(buyer_is_maker),
                source: BINANCE,
                flags: LAST,
            }]),
            Data::Depth(diff) if self.last.is_none() => {
                self.waiting.push(diff);
                Ok(vec![])
            }
            Data::Depth(diff) => self.apply(&diff, now),
        }
    }

    /// Starts the book.
    pub fn start(&mut self, snapshot: &Snapshot, now: i64) -> Result<Vec<Event>, FeedError> {
        let reset = Event {
            ts: now,
            source_ts: 0,
            price: 0,
            qty: 0,
            seq: snapshot.last,
            kind: Kind::Reset,
            side: 0,
            source: BINANCE,
            flags: LAST,
        };
        let mut events = vec![reset];
        events.extend(levels(
            &snapshot.bids,
            &snapshot.asks,
            snapshot.last,
            0,
            now,
        )?);
        self.last = Some(snapshot.last);
        for diff in std::mem::take(&mut self.waiting) {
            events.extend(self.apply(&diff, now)?);
        }
        Ok(events)
    }

    fn apply(&mut self, diff: &Diff, now: i64) -> Result<Vec<Event>, FeedError> {
        let next = self.last.map_or(0, |last| last + 1);
        if diff.last < next {
            return Ok(vec![]); // Already in the snapshot.
        }
        if diff.first > next {
            return Err(FeedError::Gap {
                expected: next,
                got: diff.first,
            });
        }
        self.last = Some(diff.last);
        levels(&diff.bids, &diff.asks, diff.last, nanos(diff.time)?, now)
    }
}

fn nanos(millis: i64) -> Result<i64, FeedError> {
    millis.checked_mul(1_000_000).ok_or_else(|| bad("time"))
}

fn levels(
    bids: &[[String; 2]],
    asks: &[[String; 2]],
    seq: u64,
    source_ts: i64,
    now: i64,
) -> Result<Vec<Event>, FeedError> {
    let both = bids
        .iter()
        .map(|l| (0, l))
        .chain(asks.iter().map(|l| (1, l)));
    let mut events = both
        .map(|(side, [price, qty])| {
            Ok(Event {
                ts: now,
                source_ts,
                price: decimal(price)?,
                qty: decimal(qty)?,
                seq,
                kind: Kind::Level,
                side,
                source: BINANCE,
                flags: 0,
            })
        })
        .collect::<Result<Vec<_>, FeedError>>()?;
    if let Some(last) = events.last_mut() {
        last.flags = LAST;
    }
    Ok(events)
}

/// Price (1e-8 USDC per ETH) and depth (1e-8 ETH that move it by 0.01%) of the pool.
pub fn pool_state(sqrt_price_x96: U256, liquidity: u128) -> Option<(i64, i64)> {
    // Fits for every price this pool can sensibly have; others give `None`.
    let square = sqrt_price_x96
        .checked_mul(sqrt_price_x96)
        .filter(|s| !s.is_zero())?;
    // 10^20 * 2^192 has 259 bits, so it is divided in 512 bits.
    let wide = |x: U256| U512::from_limbs_slice(x.as_limbs());
    let price = (wide(U256::from(10).pow(U256::from(20))) << 192_usize) / wide(square);
    let unit = U256::from(10).pow(U256::from(15)) << 96_usize;
    let depth = U256::from(liquidity).checked_mul(sqrt_price_x96)? * U256::from(5) / unit;
    Some((price.try_into().ok()?, depth.try_into().ok()?))
}

/// Reads blocks and the pool from an Ethereum node.
#[derive(Debug, Clone)]
pub struct Node {
    client: reqwest::Client,
    url: String,
}

impl Node {
    /// Uses the JSON-RPC endpoint `url`.
    pub fn new(client: reqwest::Client, url: String) -> Self {
        Self { client, url }
    }

    async fn call(&self, requests: Value) -> Result<Value, FeedError> {
        let reply = self.client.post(&self.url).json(&requests).send().await?;
        Ok(reply.error_for_status()?.json().await?)
    }

    /// Number, time and base fee of the newest block, if it is newer than `after`, with the pool's
    /// state in it, as events without a time of receipt.
    pub async fn newer(&self, after: u64) -> Result<Option<(u64, [Event; 2])>, FeedError> {
        let request = json!({"jsonrpc": "2.0", "id": 1, "method": "eth_getBlockByNumber",
            "params": ["latest", false]});
        let block = self.call(request).await?;
        let header = |name: &str| quantity(&block["result"][name]);
        let number = u64::try_from(header("number")?).map_err(bad)?;
        if number <= after {
            return Ok(None);
        }
        let read = |id: u8, data: &str| {
            json!({"jsonrpc": "2.0", "id": id, "method": "eth_call",
                "params": [{"to": POOL, "data": data}, {"blockHash": block["result"]["hash"]}]})
        };
        let (slot0, liquidity) =
            futures::try_join!(self.call(read(1, SLOT0)), self.call(read(2, LIQUIDITY)),)?;
        // The price is the first of seven words.
        let word = slot0["result"].as_str().and_then(|hex| hex.get(..66));
        let (price, depth) = pool_state(
            quantity(&json!(word))?,
            quantity(&liquidity["result"])?.try_into().map_err(bad)?,
        )
        .ok_or_else(|| bad("pool state"))?;
        let seconds: i64 = header("timestamp")?.try_into().map_err(bad)?;
        let event = |kind, price, qty| Event {
            ts: 0,
            source_ts: seconds * 1_000_000_000,
            price,
            qty,
            seq: number << 16,
            kind,
            side: 0,
            source: UNISWAP,
            flags: LAST,
        };
        let fee = header("baseFeePerGas")?.try_into().map_err(bad)?;
        Ok(Some((
            number,
            [event(Kind::Gas, fee, 0), event(Kind::Pool, price, depth)],
        )))
    }
}

fn quantity(value: &Value) -> Result<U256, FeedError> {
    let text = value.as_str().and_then(|text| text.strip_prefix("0x"));
    let text = text.ok_or_else(|| bad(format!("answer {value}")))?;
    U256::from_str_radix(text, 16).map_err(bad)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn diff(first: u64, last: u64, price: &str, qty: &str) -> String {
        json!({"stream": "ethusdc@depth@100ms", "data": {"e": "depthUpdate", "E": 5, "s": "ETHUSDC",
            "U": first, "u": last, "b": [[price, qty]], "a": []}})
        .to_string()
    }

    fn snapshot(last: u64) -> Snapshot {
        serde_json::from_value(json!({"lastUpdateId": last,
            "bids": [["10.00", "1.5"]], "asks": [["11.00", "2"]]}))
        .unwrap()
    }

    #[test]
    fn decimals_are_exact() {
        assert_eq!(decimal("1575.88000000").unwrap(), 157_588_000_000);
        assert_eq!(decimal("0.00000001").unwrap(), 1);
        assert_eq!(decimal("7").unwrap(), 700_000_000);
        for wrong in ["", ".5", "-1", "1.000000001", "1e3", "99999999999999"] {
            assert!(decimal(wrong).is_err(), "{wrong}");
        }
    }

    #[test]
    fn book_starts_from_the_snapshot_and_the_changes_after_it() {
        let mut feed = Binance::default();
        assert!(feed.message(&diff(1, 9, "1", "1"), 1).unwrap().is_empty());
        assert!(feed.message(&diff(10, 12, "2", "1"), 2).unwrap().is_empty());
        let events = feed.start(&snapshot(10), 3).unwrap();
        // The first change is older than the snapshot; the second overlaps it.
        let kinds: Vec<_> = events.iter().map(|e| (e.kind, e.price, e.side)).collect();
        let price = |x: i64| x * 100_000_000;
        assert_eq!(
            kinds,
            [
                (Kind::Reset, 0, 0),
                (Kind::Level, price(10), 0),
                (Kind::Level, price(11), 1),
                (Kind::Level, price(2), 0)
            ]
        );
        assert_eq!(feed.message(&diff(13, 13, "2", "0"), 4).unwrap()[0].qty, 0);
    }

    #[test]
    fn missing_changes_are_noticed() {
        let mut feed = Binance::default();
        feed.start(&snapshot(10), 1).unwrap();
        feed.message(&diff(11, 12, "2", "1"), 2).unwrap();
        assert!(matches!(
            feed.message(&diff(14, 15, "2", "1"), 3),
            Err(FeedError::Gap {
                expected: 13,
                got: 14
            })
        ));
        let mut late = Binance::default();
        late.message(&diff(20, 21, "2", "1"), 1).unwrap();
        assert!(late.start(&snapshot(10), 2).is_err());
    }

    #[test]
    fn trades_carry_the_takers_side() {
        let trade = |maker: bool| {
            let text = json!({"stream": "ethusdc@aggTrade", "data": {"e": "aggTrade", "E": 1, "s": "ETHUSDC",
                "a": 7, "p": "1575.88", "q": "0.5", "f": 1, "l": 2, "T": 1_798_216_479_000_i64, "m": maker}});
            Binance::default().message(&text.to_string(), 9).unwrap()[0]
        };
        assert_eq!((trade(false).side, trade(true).side), (0, 1));
        assert_eq!(trade(true).source_ts, 1_798_216_479_000_000_000);
        assert_eq!((trade(true).ts, trade(true).seq), (9, 7));
    }

    /// First swap of benchmarks/market/pool.csv.gz, with the price and depth that
    /// scripts/record-history.py computes with exact integers.
    #[test]
    fn pool_state_agrees_with_the_recorder() {
        let root = U256::from(1_947_813_565_023_672_081_869_754_385_942_919_u128);
        let (price, depth) = pool_state(root, 3_747_364_078_348_250_150).unwrap();
        assert_eq!((price, depth), (165_449_094_803, 460_642_172));
        assert!(pool_state(U256::ZERO, 1).is_none());
        assert!(pool_state(U256::MAX, 1).is_none());
    }
}
