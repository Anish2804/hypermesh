//! `hm-svm-sim`: quotes for Raydium's constant-product pools, read straight from account data.
//!
//! Port of raydium-io/raydium-cp-swap (`curve/`, `states/`). `contracts/solana/tests` compares it with
//! the mainnet program running in LiteSVM. Read-only: nothing here trades on Solana.
#![deny(clippy::float_arithmetic)]

/// Fee rates are in millionths.
const RATE: u128 = 1_000_000;
/// Length of the pool account's fields up to and including the creator fees.
const POOL_LENGTH: usize = 413;
const CONFIG_LENGTH: usize = 116;

/// A pool as of its accounts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Pool {
    /// Tokens that belong to the liquidity providers: vault balances without fees owed to others.
    pub reserves: [u64; 2],
    /// Trading fee on the input.
    pub trade_fee: u64,
    /// Pool creator's fee, zero if switched off.
    pub creator_fee: u64,
    /// Whether the creator's fee is taken from the input, for each input token.
    pub creator_fee_on_input: [bool; 2],
}

fn number(data: &[u8], at: usize) -> Option<u64> {
    let bytes = data.get(at..at + 8)?;
    Some(u64::from_le_bytes(bytes.try_into().ok()?))
}

/// `ceil(amount * rate / 1e6)`.
fn fee(amount: u128, rate: u64) -> Option<u128> {
    Some(amount.checked_mul(rate.into())?.div_ceil(RATE))
}

impl Pool {
    /// Reads the data of the pool and config accounts, with the balances of vaults 0 and 1. `None`
    /// if they are too short or make no sense, or if swaps are switched off.
    pub fn read(pool: &[u8], config: &[u8], vaults: [u64; 2]) -> Option<Self> {
        if pool.len() < POOL_LENGTH || config.len() < CONFIG_LENGTH {
            return None;
        }
        // Behind the discriminator and ten keys: the authority's bump, then the status bits.
        if pool[329] & 0b100 != 0 {
            return None;
        }
        let owed = |token: usize| {
            [341, 357, 397].iter().try_fold(0u64, |sum, at| {
                sum.checked_add(number(pool, at + 8 * token)?)
            })
        };
        let enabled = pool[390] != 0;
        Some(Self {
            reserves: [
                vaults[0].checked_sub(owed(0)?)?,
                vaults[1].checked_sub(owed(1)?)?,
            ],
            trade_fee: number(config, 12)?,
            creator_fee: if enabled { number(config, 108)? } else { 0 },
            creator_fee_on_input: match pool[389] {
                0 => [true, true],
                1 => [true, false],
                2 => [false, true],
                _ => return None,
            },
        })
    }

    /// Output for exactly `amount_in` of token 0 or 1. `None` if the program would refuse.
    pub fn quote(&self, token0_in: bool, amount_in: u64) -> Option<u64> {
        let input = usize::from(!token0_in);
        let (r_in, r_out) = (self.reserves[input].into(), self.reserves[1 - input].into());
        let amount = u128::from(amount_in);
        let on_input = self.creator_fee_on_input[input];
        let rate = if on_input {
            self.trade_fee.checked_add(self.creator_fee)?
        } else {
            self.trade_fee
        };
        // The program divides by both reserves for its price, and by this rate to split the fee.
        if self.reserves.contains(&0) || (on_input && rate == 0) {
            return None;
        }
        let less_fee = amount.checked_sub(fee(amount, rate)?)?;
        let swapped = less_fee
            .checked_mul(r_out)?
            .checked_div(u128::checked_add(r_in, less_fee)?)?;
        let out = if on_input {
            swapped
        } else {
            swapped.checked_sub(fee(swapped, self.creator_fee)?)?
        };
        u64::try_from(out).ok().filter(|out| *out > 0)
    }
}
