//! Uniswap v2: constant product with a 0.3% fee on the input.

use alloy::primitives::U256;

/// Output for exactly `amount_in`. `None` if a reserve or the input is zero, or on overflow; reserves
/// are 112 bits, so that needs an input no token supply reaches.
#[inline]
pub fn amount_out(amount_in: U256, reserve_in: U256, reserve_out: U256) -> Option<U256> {
    if amount_in.is_zero() || reserve_in.is_zero() || reserve_out.is_zero() {
        return None;
    }
    let with_fee = amount_in.checked_mul(U256::from(997))?;
    let numerator = with_fee.checked_mul(reserve_out)?;
    let denominator = reserve_in
        .checked_mul(U256::from(1000))?
        .checked_add(with_fee)?;
    Some(numerator / denominator)
}
