//! The state of all pools of one token pair, kept current from normalized updates.

use alloy::primitives::{Address, U256};
use hm_evm_sim::{v2, v3};
use hm_normalizer::{Change, Update};

/// Room for new ticks, so that adding liquidity doesn't allocate.
const SPARE_TICKS: usize = 1_024;

/// State of a pool.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum State {
    /// Uniswap v2 reserves.
    V2(U256, U256),
    /// Uniswap v3.
    V3(v3::Pool),
}

impl State {
    /// Output for exactly `amount_in`. `None` if the pool can't take it all.
    #[inline]
    pub fn quote(&self, zero_for_one: bool, amount_in: U256) -> Option<U256> {
        match self {
            Self::V2(reserve0, reserve1) if zero_for_one => {
                v2::amount_out(amount_in, *reserve0, *reserve1)
            }
            Self::V2(reserve0, reserve1) => v2::amount_out(amount_in, *reserve1, *reserve0),
            Self::V3(pool) => pool
                .swap(zero_for_one, amount_in)
                .filter(|swap| swap.amount_in == amount_in)
                .map(|swap| swap.amount_out),
        }
    }
}

/// What an update did to the market.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Applied {
    /// The pool at this position changed.
    Changed(usize),
    /// Another market's pool, or an update already applied.
    Ignored,
    /// The state can't be trusted any more and must be loaded again: the node took a log back, or
    /// the update doesn't fit the state.
    Reload,
}

/// All pools of a token pair.
#[derive(Debug, Clone)]
pub struct Market {
    pools: Vec<(Address, State)>,
    /// Position of the last update: block and log index.
    at: (u64, u32),
}

impl Market {
    /// Pools as they were after `block`.
    pub fn new(mut pools: Vec<(Address, State)>, block: u64) -> Self {
        for (_, state) in &mut pools {
            if let State::V3(pool) = state {
                pool.ticks.reserve(SPARE_TICKS);
            }
        }
        Self {
            pools,
            at: (block, u32::MAX),
        }
    }

    /// The pools.
    pub fn pools(&self) -> &[(Address, State)] {
        &self.pools
    }

    /// Applies one update. After [`Applied::Reload`] the market must not be used.
    pub fn apply(&mut self, update: &Update) -> Applied {
        let Some(index) = self.pools.iter().position(|(a, _)| *a == update.pool) else {
            return Applied::Ignored;
        };
        if update.removed {
            return Applied::Reload;
        }
        let at = (update.block, update.log_index);
        if at <= self.at {
            return Applied::Ignored;
        }
        self.at = at;
        let done = match (&mut self.pools[index].1, update.change) {
            (State::V2(reserve0, reserve1), Change::Reserves(new0, new1)) => {
                (*reserve0, *reserve1) = (U256::from(new0), U256::from(new1));
                Some(())
            }
            (
                State::V3(pool),
                Change::Price {
                    sqrt_price,
                    liquidity,
                    tick,
                },
            ) => {
                (pool.sqrt_price, pool.liquidity, pool.tick) = (sqrt_price, liquidity, tick);
                Some(())
            }
            (
                State::V3(pool),
                Change::Liquidity {
                    lower,
                    upper,
                    delta,
                },
            ) => add_liquidity(pool, lower, upper, delta),
            _ => None,
        };
        done.map_or(Applied::Reload, |()| Applied::Changed(index))
    }
}

fn add_liquidity(pool: &mut v3::Pool, lower: i32, upper: i32, delta: i128) -> Option<()> {
    if delta == 0 {
        return Some(()); // Collecting fees burns zero.
    }
    for (index, net) in [(lower, delta), (upper, delta.checked_neg()?)] {
        match pool.ticks.binary_search_by_key(&index, |t| t.index) {
            Ok(at) => {
                let tick = &mut pool.ticks[at];
                tick.gross = tick.gross.checked_add_signed(delta)?;
                tick.net = tick.net.checked_add(net)?;
                if tick.gross == 0 {
                    pool.ticks.remove(at);
                }
            }
            Err(at) => {
                let gross = u128::try_from(delta).ok()?;
                pool.ticks.insert(at, v3::Tick { index, net, gross });
            }
        }
    }
    if (lower..upper).contains(&pool.tick) {
        pool.liquidity = pool.liquidity.checked_add_signed(delta)?;
    }
    Some(())
}
