//! Two-pool arbitrage: buy a token where it is cheap and sell it where it is dear, in one
//! transaction, after the trade that moved the price has already happened.

use alloy::primitives::U256;

use crate::market::Market;

/// Search steps after the best power of two is known. Each narrows the range to 5/8 or less.
const STEPS: u32 = 24;

/// What to look for.
#[derive(Debug, Clone, Copy)]
pub struct Search {
    /// The profit is in token0 instead of token1.
    pub base_is_token0: bool,
    /// Smallest trade. A price gap too small for this size counts as none.
    pub min_input: U256,
    /// Largest trade: what can be borrowed.
    pub max_input: U256,
    /// Least profit worth reporting, before gas.
    pub min_profit: U256,
}

/// A profitable trade.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Opportunity {
    /// Pool that takes the base token first.
    pub buy: usize,
    /// Pool that gives the base token back.
    pub sell: usize,
    /// Base token to put in.
    pub amount_in: U256,
    /// Base token gained.
    pub profit: U256,
}

fn double(amount: U256) -> U256 {
    amount.saturating_mul(U256::from(2))
}

fn three_eighths(range: U256) -> U256 {
    (range.saturating_mul(U256::from(3)) / U256::from(8)).max(U256::ONE)
}

impl Search {
    /// Profit of putting `amount` through pools `buy` and `sell`. `None` for a loss.
    #[inline]
    pub fn profit(&self, market: &Market, buy: usize, sell: usize, amount: U256) -> Option<U256> {
        let pools = market.pools();
        let bought = pools[buy].1.quote(self.base_is_token0, amount)?;
        let back = pools[sell].1.quote(!self.base_is_token0, bought)?;
        back.checked_sub(amount).filter(|p| !p.is_zero())
    }

    /// Best trade through one ordered pair of pools.
    ///
    /// The marginal price only gets worse with size, so the profit rises to a single peak. If the
    /// smallest trade loses, every larger one does too.
    pub fn best(&self, market: &Market, buy: usize, sell: usize) -> Option<Opportunity> {
        let profit = |amount| self.profit(market, buy, sell, amount);
        let mut best = (profit(self.min_input)?, self.min_input);
        loop {
            let amount = double(best.1).min(self.max_input);
            match profit(amount) {
                Some(p) if p > best.0 && amount > best.1 => best = (p, amount),
                _ => break,
            }
        }
        let mut low = (best.1 / U256::from(2)).max(self.min_input);
        let mut high = double(best.1).min(self.max_input);
        for _ in 0..STEPS {
            let left = best.1 - low;
            let right = high - best.1;
            if left.max(right) <= U256::ONE {
                break;
            }
            // Probe 3/8 into the longer side. The peak stays between `low` and `high`.
            let probe = if right > left {
                best.1 + three_eighths(right)
            } else {
                best.1 - three_eighths(left)
            };
            match profit(probe) {
                Some(p) if p > best.0 => {
                    if probe > best.1 {
                        low = best.1;
                    } else {
                        high = best.1;
                    }
                    best = (p, probe);
                }
                _ if probe > best.1 => high = probe,
                _ => low = probe,
            }
        }
        (best.0 >= self.min_profit).then_some(Opportunity {
            buy,
            sell,
            amount_in: best.1,
            profit: best.0,
        })
    }

    /// Best trade that involves the pool that just changed. Others were checked when they changed.
    pub fn after_change(&self, market: &Market, changed: usize) -> Option<Opportunity> {
        (0..market.pools().len())
            .filter(|other| *other != changed)
            .flat_map(|other| [(changed, other), (other, changed)])
            .filter_map(|(buy, sell)| self.best(market, buy, sell))
            .max_by_key(|o| o.profit)
    }
}
