//! The strategy and its simulated fills, docs/specs/backtester.md. Must do exactly what the C++ engine
//! does: `scripts/backtest.sh` compares every fill.

use std::collections::BTreeMap;

use hm_risk::{Breaker, Stop};
use serde::Serialize;

use crate::log::{Event, Kind};

/// 1e-8: units of a dollar and of an ETH.
pub const UNIT: i64 = 100_000_000;
const MILLION: i64 = 1_000_000;
const SECOND: i64 = 1_000_000_000;
const SLOT: i64 = 12 * SECOND;
const SLOT_OFFSET: i64 = 11 * SECOND;
const MAX_IMPACT: i64 = 20_000;
const SAMPLE_SLOTS: i64 = 300;

fn narrow(x: i128) -> i64 {
    i64::try_from(x).unwrap_or(if x < 0 { i64::MIN } else { i64::MAX })
}

fn mul_div(a: i64, b: i64, c: i64) -> i64 {
    narrow(i128::from(a) * i128::from(b) / i128::from(c))
}

fn value(price: i64, qty: i64) -> i64 {
    mul_div(price, qty, UNIT)
}

fn ppm(x: i64, rate: i64) -> i64 {
    mul_div(x, rate, MILLION)
}

/// Strategy, market model and limits. Units and meaning are those of the specification.
#[derive(Debug, Clone, Serialize)]
#[allow(missing_docs)]
pub struct Settings {
    pub entry: i64,
    pub exit: i64,
    pub size: i64,
    pub block_delay: i64,
    pub cex_latency: i64,
    pub cex_fee: i64,
    pub pool_fee: i64,
    pub slippage: i64,
    pub max_book_slippage: i64,
    pub tolerance: i64,
    pub gas_units: i64,
    pub priority_fee: i64,
    pub max_position: i64,
    pub max_loss: i64,
    pub max_reverts: i64,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            entry: 0,
            exit: 0,
            size: 2 * UNIT,
            block_delay: 4 * SECOND,
            cex_latency: SECOND / 10,
            cex_fee: 1_000,
            pool_fee: 500,
            slippage: 100,
            max_book_slippage: 2_000,
            tolerance: 500,
            gas_units: 150_000,
            priority_fee: 1_000_000_000,
            max_position: 10 * UNIT,
            max_loss: 1_000 * UNIT,
            max_reverts: 20,
        }
    }
}

impl Settings {
    /// Changes one setting by name.
    pub fn set(&mut self, name: &str, value: i64) -> Result<(), String> {
        let field = match name {
            "entry" => &mut self.entry,
            "exit" => &mut self.exit,
            "size" => &mut self.size,
            "block_delay" => &mut self.block_delay,
            "cex_latency" => &mut self.cex_latency,
            "cex_fee" => &mut self.cex_fee,
            "pool_fee" => &mut self.pool_fee,
            "slippage" => &mut self.slippage,
            "max_book_slippage" => &mut self.max_book_slippage,
            "tolerance" => &mut self.tolerance,
            "gas_units" => &mut self.gas_units,
            "priority_fee" => &mut self.priority_fee,
            "max_position" => &mut self.max_position,
            "max_loss" => &mut self.max_loss,
            "max_reverts" => &mut self.max_reverts,
            _ => return Err(format!("unknown setting {name}")),
        };
        *field = value;
        Ok(())
    }

    fn valid(&self) -> bool {
        self.size > 0
            && self.cex_latency > 0
            && self.block_delay > self.cex_latency
            && self.block_delay + self.cex_latency < SLOT
    }
}

/// Where a fill happened.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(missing_docs)]
pub enum FillKind {
    Pool = 0,
    Cex = 1,
    Revert = 2,
    Close = 3,
}

impl FillKind {
    /// Name in the database.
    pub fn name(self) -> &'static str {
        match self {
            Self::Pool => "pool",
            Self::Cex => "cex",
            Self::Revert => "revert",
            Self::Close => "close",
        }
    }
}

/// A simulated fill.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(missing_docs)]
pub struct Fill {
    pub ts: i64,
    pub kind: FillKind,
    /// Pool: 1 sells ETH. Binance: 1 buys ETH.
    pub dir: i64,
    pub price: i64,
    pub qty: i64,
    pub cost: i64,
    pub cash: i64,
}

/// What was decided in a slot, and why.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(missing_docs)]
pub struct Decision {
    pub ts: i64,
    pub action: Action,
    /// Expected profit in ppm of selling and buying ETH in the pool. `None`: not allowed or too large.
    pub edges: [Option<i64>; 2],
    pub equity: i64,
    pub position: i64,
}

/// See [`Decision`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(missing_docs)]
pub enum Action {
    Sell,
    Buy,
    /// No trade is good enough.
    Wait,
    /// The last trade isn't hedged yet.
    Hedging,
    /// A limit stopped the strategy.
    Halted(Stop),
    /// Too close to the end.
    Ending,
}

impl Action {
    /// Name in the database.
    pub fn name(self) -> &'static str {
        match self {
            Self::Sell => "sell",
            Self::Buy => "buy",
            Self::Wait => "wait",
            Self::Hedging => "hedging",
            Self::Halted(Stop::Loss) => "halted: loss",
            Self::Halted(Stop::Reverts) => "halted: reverts",
            Self::Ending => "ending",
        }
    }
}

#[derive(Debug, Clone, Copy, Default)]
struct Pool {
    price: i64,
    depth: i64,
}

#[derive(Debug, Clone, Copy)]
struct Order {
    dir: i64,
    qty: i64,
    limit: i64,
    before: Pool,
}

#[derive(Debug, Clone, Copy)]
enum Step {
    Look,
    Decide,
    Hedge,
}

/// Bids and asks by price.
#[derive(Debug, Default)]
struct Book([BTreeMap<i64, i64>; 2]);

impl Book {
    /// Amount and value that a buy (`dir` 1) or sell gets, not worse than `limit`.
    fn take(&self, dir: i64, qty: i64, limit: i64) -> (i64, i64) {
        let (mut taken, mut paid) = (0, 0);
        let mut level = |(price, available): (&i64, &i64)| {
            if dir * (price - limit) > 0 || taken == qty {
                return false;
            }
            let part = (qty - taken).min(*available);
            taken += part;
            paid += value(*price, part);
            true
        };
        if dir > 0 {
            self.0[1].iter().all(&mut level);
        } else {
            self.0[0].iter().rev().all(&mut level);
        }
        (taken, paid)
    }
}

/// Strategy and simulated accounts.
#[derive(Debug)]
pub struct Engine {
    s: Settings,
    end: i64,
    slot: i64,
    next: i64,
    step: Step,
    last: i64,
    seen: i64,
    pool: Pool,
    base_fee: Option<i64>,
    book: Book,
    order: Option<Order>,
    open: i64,
    cash: i64,
    eth: i64,
    position: i64,
    breaker: Breaker,
    halted: Option<Stop>,
    hash: u64,
    samples: usize,
    /// Fills so far. May be drained.
    pub fills: Vec<Fill>,
    /// Decisions so far. May be drained.
    pub decisions: Vec<Decision>,
}

/// The end of a run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(missing_docs)]
pub struct Summary {
    pub hash: u64,
    pub profit: i64,
    pub samples: usize,
    pub halted: Option<Stop>,
}

impl Engine {
    /// For events in `[start, end)`. `None` if the settings are impossible.
    pub fn new(settings: Settings, start: i64, end: i64) -> Option<Self> {
        if !settings.valid() {
            return None;
        }
        let slot = SLOT_OFFSET + (start - SLOT_OFFSET + SLOT - 1) / SLOT * SLOT;
        Some(Self {
            end,
            slot,
            next: slot + settings.block_delay - settings.cex_latency,
            step: Step::Look,
            last: 0,
            seen: 0,
            pool: Pool::default(),
            base_fee: None,
            book: Book::default(),
            order: None,
            open: 0,
            cash: 0,
            eth: 0,
            position: 0,
            breaker: Breaker::new(settings.max_loss, settings.max_reverts),
            halted: None,
            hash: 0xcbf2_9ce4_8422_2325,
            samples: 0,
            fills: Vec::new(),
            decisions: Vec::new(),
            s: settings,
        })
    }

    /// Handles the next event.
    pub fn on(&mut self, event: &Event) {
        while self.next <= event.ts {
            self.step();
        }
        match event.kind {
            Kind::Trade => self.last = event.price,
            Kind::Level => {
                let side = &mut self.book.0[usize::from(event.side)];
                if event.qty == 0 {
                    side.remove(&event.price);
                } else {
                    side.insert(event.price, event.qty);
                }
            }
            Kind::Reset => self.book = Book::default(),
            Kind::Pool => {
                self.pool = Pool {
                    price: event.price,
                    depth: event.qty,
                }
            }
            Kind::Gas => self.base_fee = Some(event.price),
        }
    }

    /// Ends the run at `end`, which may be earlier than planned, and closes the position.
    pub fn finish(&mut self, end: i64) -> Summary {
        while self.next < end {
            self.step();
        }
        if self.position != 0 && self.last > 0 {
            let held = self.position.abs();
            let rate = self.s.cex_fee + self.s.pool_fee + self.s.slippage;
            let cost = ppm(value(self.last, held), rate) + self.gas(self.last);
            self.cash -= cost;
            let dir = -self.position.signum();
            self.fill(end, FillKind::Close, dir, self.last, held, cost);
            self.position = 0;
        }
        self.sample(end);
        Summary {
            hash: self.hash,
            profit: self.equity(),
            samples: self.samples,
            halted: self.halted,
        }
    }

    fn step(&mut self) {
        let (delay, latency) = (self.s.block_delay, self.s.cex_latency);
        match self.step {
            Step::Look => {
                self.seen = self.last;
                self.step = Step::Decide;
                self.next = self.slot + delay;
            }
            Step::Decide => {
                if self.seen > 0 && self.pool.price > 0 && self.base_fee.is_some() {
                    self.decide(self.next);
                }
                self.step = Step::Hedge;
                self.next = self.slot + delay + latency;
            }
            Step::Hedge => {
                if self.open != 0 {
                    self.hedge(self.next);
                }
                self.step = Step::Look;
                self.slot += SLOT;
                self.next = self.slot + delay - latency;
            }
        }
    }

    fn gas(&self, price: i64) -> i64 {
        let fee = self.base_fee.unwrap_or(0) + self.s.priority_fee;
        let wei = i128::from(self.s.gas_units) * i128::from(fee);
        narrow(wei * i128::from(price) / 1_000_000_000_000_000_000)
    }

    /// Price after impact and the pool's fee.
    fn execute(&self, pool: Pool, dir: i64, qty: i64) -> Option<i64> {
        if pool.depth <= 0 {
            return None;
        }
        let impact = mul_div(qty, 50, pool.depth);
        if impact > MAX_IMPACT {
            return None;
        }
        let moved = pool.price - dir * ppm(pool.price, impact);
        Some(moved - dir * ppm(moved, self.s.pool_fee)).filter(|price| *price != 0)
    }

    fn decide(&mut self, now: i64) {
        self.settle(now);
        if ((self.slot - SLOT_OFFSET) / SLOT) % SAMPLE_SLOTS == 0 {
            self.sample(now);
        }
        let equity = self.equity();
        self.halted = self.breaker.check(equity);
        let mut edges = [None; 2];
        let action = if let Some(stop) = self.halted {
            Action::Halted(stop)
        } else if self.open != 0 {
            Action::Hedging
        } else if self.slot + 2 * SLOT > self.end {
            Action::Ending
        } else {
            self.send(&mut edges)
        };
        self.decisions.push(Decision {
            ts: now,
            action,
            edges,
            equity,
            position: self.position,
        });
    }

    fn send(&mut self, edges: &mut [Option<i64>; 2]) -> Action {
        for (dir, edge) in [1, -1].into_iter().zip(edges) {
            let smaller = self.position * dir < 0;
            let qty = if smaller {
                self.s.size.min(self.position.abs())
            } else {
                self.s.size
            };
            if (self.position + dir * qty).abs() > self.s.max_position {
                continue;
            }
            let Some(exec) = self.execute(self.pool, dir, qty) else {
                continue;
            };
            let found = mul_div(dir * (exec - self.seen), MILLION, self.seen)
                - self.s.cex_fee
                - self.s.slippage
                - mul_div(self.gas(self.seen), MILLION, value(self.seen, qty));
            *edge = Some(found);
            if found >= if smaller { self.s.exit } else { self.s.entry } {
                self.order = Some(Order {
                    dir,
                    qty,
                    limit: exec - dir * ppm(exec, self.s.tolerance),
                    before: self.pool,
                });
                return if dir > 0 { Action::Sell } else { Action::Buy };
            }
        }
        Action::Wait
    }

    fn settle(&mut self, now: i64) {
        let Some(order) = self.order.take() else {
            return;
        };
        let (dir, qty) = (order.dir, order.qty);
        let prices = [order.before.price, self.pool.price];
        let worse = Pool {
            price: if dir > 0 {
                prices[0].min(prices[1])
            } else {
                prices[0].max(prices[1])
            },
            depth: order.before.depth.min(self.pool.depth),
        };
        let exec = self.execute(worse, dir, qty);
        let cost = self.gas(self.seen);
        self.cash -= cost;
        let filled = exec.filter(|price| dir * (price - order.limit) >= 0);
        self.breaker.record(filled.is_none());
        let Some(price) = filled else {
            self.fill(now, FillKind::Revert, dir, exec.unwrap_or(0), qty, cost);
            return;
        };
        self.cash += dir * value(price, qty);
        self.eth -= dir * qty;
        self.position += dir * qty;
        self.open = dir * qty;
        self.fill(now, FillKind::Pool, dir, price, qty, cost);
    }

    fn hedge(&mut self, now: i64) {
        let dir = self.open.signum();
        let want = self.open.abs();
        let (qty, paid) = if self.book.0.iter().any(BTreeMap::is_empty) {
            let price = self.last + dir * ppm(self.last, self.s.slippage);
            (want, value(price, want))
        } else {
            let limit = self.last + dir * ppm(self.last, self.s.max_book_slippage);
            self.book.take(dir, want, limit)
        };
        if qty == 0 {
            return;
        }
        let fee = ppm(paid, self.s.cex_fee);
        self.cash -= dir * paid + fee;
        self.eth += dir * qty;
        self.open -= dir * qty;
        let price = mul_div(paid, UNIT, qty);
        self.fill(now, FillKind::Cex, dir, price, qty, fee);
    }

    /// Profit so far, with unhedged ETH at the last price.
    pub fn equity(&self) -> i64 {
        self.cash + value(self.last, self.eth)
    }

    fn sample(&mut self, now: i64) {
        self.samples += 1;
        self.mix(&[now, self.equity(), self.position]);
    }

    fn fill(&mut self, ts: i64, kind: FillKind, dir: i64, price: i64, qty: i64, cost: i64) {
        let cash = self.cash;
        self.mix(&[ts, kind as i64, dir, price, qty, cost, cash]);
        self.fills.push(Fill {
            ts,
            kind,
            dir,
            price,
            qty,
            cost,
            cash,
        });
    }

    fn mix(&mut self, words: &[i64]) {
        for word in words {
            self.hash = (self.hash ^ word.cast_unsigned()).wrapping_mul(0x100_0000_01b3);
        }
    }
}
