//! Uniswap v3: exact-input swaps over a pool's initialized ticks.
//!
//! Follows `UniswapV3Pool.swap` step by step, including its stops at the edges of tick bitmap words,
//! because every stop rounds. Port of the v3-core libraries TickMath, SqrtPriceMath, SwapMath and
//! TickBitmap.

use alloy::primitives::ruint::UintTryFrom;
use alloy::primitives::{U160, U256, U512, uint};

/// Lowest and highest tick.
pub const MAX_TICK: i32 = 887_272;
/// `TickMath.MIN_SQRT_RATIO`.
pub const MIN_SQRT_PRICE: U256 = uint!(4295128739_U256);
/// `TickMath.MAX_SQRT_RATIO`.
pub const MAX_SQRT_PRICE: U256 = uint!(1461446703485210103287273052203988822378723970342_U256);
const Q96: U256 = uint!(0x1000000000000000000000000_U256);
const FEE_UNITS: U256 = uint!(1000000_U256);

/// Factors `sqrt(1.0001)^-(2^i)` as Q128, for bits 1 to 19 of the tick.
const RATIOS: [U256; 19] = [
    uint!(0xfff97272373d413259a46990580e213a_U256),
    uint!(0xfff2e50f5f656932ef12357cf3c7fdcc_U256),
    uint!(0xffe5caca7e10e4e61c3624eaa0941cd0_U256),
    uint!(0xffcb9843d60f6159c9db58835c926644_U256),
    uint!(0xff973b41fa98c081472e6896dfb254c0_U256),
    uint!(0xff2ea16466c96a3843ec78b326b52861_U256),
    uint!(0xfe5dee046a99a2a811c461f1969c3053_U256),
    uint!(0xfcbe86c7900a88aedcffc83b479aa3a4_U256),
    uint!(0xf987a7253ac413176f2b074cf7815e54_U256),
    uint!(0xf3392b0822b70005940c7a398e4b70f3_U256),
    uint!(0xe7159475a2c29b7443b29c7fa6e889d9_U256),
    uint!(0xd097f3bdfd2022b8845ad8f792aa5825_U256),
    uint!(0xa9f746462d870fdf8a65dc1f90e061e5_U256),
    uint!(0x70d869a156d2a1b890bb3df62baf32f7_U256),
    uint!(0x31be135f97d08fd981231505542fcfa6_U256),
    uint!(0x9aa508b5b7a84e1c677de54f3e99bc9_U256),
    uint!(0x5d6af8dedb81196699c329225ee604_U256),
    uint!(0x2216e584f5fa1ea926041bedfe98_U256),
    uint!(0x48a170391f7dc42444e8fa2_U256),
];

/// `floor(a * b / d)` with a 512-bit product. `None` if it doesn't fit or `d` is zero.
#[inline]
fn mul_div(a: U256, b: U256, d: U256) -> Option<U256> {
    if let Some(product) = a.checked_mul(b) {
        return product.checked_div(d);
    }
    let product: U512 = a.widening_mul(b);
    U256::uint_try_from(product.checked_div(U512::from(d))?).ok()
}

#[inline]
fn mul_div_up(a: U256, b: U256, d: U256) -> Option<U256> {
    if let Some(product) = a.checked_mul(b) {
        return div_up(product, d);
    }
    let product: U512 = a.widening_mul(b);
    let d = U512::from(d);
    if d.is_zero() {
        return None;
    }
    let (quotient, rest) = product.div_rem(d);
    let up = U512::from(u8::from(!rest.is_zero()));
    U256::uint_try_from(quotient + up).ok()
}

#[inline]
fn div_up(a: U256, d: U256) -> Option<U256> {
    if d.is_zero() {
        return None;
    }
    let (quotient, rest) = a.div_rem(d);
    Some(quotient + U256::from(u8::from(!rest.is_zero())))
}

/// `TickMath.getSqrtRatioAtTick`: `sqrt(1.0001^tick)` as Q96. `None` outside the tick range.
pub fn sqrt_price_at(tick: i32) -> Option<U256> {
    let magnitude = tick.unsigned_abs();
    if magnitude > MAX_TICK.unsigned_abs() {
        return None;
    }
    let mut ratio = if magnitude & 1 == 1 {
        uint!(0xfffcb933bd6fad37aa2d162d1a594001_U256)
    } else {
        U256::ONE << 128
    };
    for (bit, factor) in RATIOS.iter().enumerate() {
        if magnitude & (2 << bit) != 0 {
            ratio = (ratio * factor) >> 128;
        }
    }
    if tick > 0 {
        ratio = U256::MAX / ratio;
    }
    let low = ratio & U256::from(u32::MAX);
    Some((ratio >> 32) + U256::from(u8::from(!low.is_zero())))
}

/// Token0 between two prices, for liquidity `l`.
#[inline]
fn amount0(a: U256, b: U256, l: U256, up: bool) -> Option<U256> {
    let (a, b) = if a > b { (b, a) } else { (a, b) };
    let numerator: U256 = l << 96;
    if up {
        div_up(mul_div_up(numerator, b - a, b)?, a)
    } else {
        mul_div(numerator, b - a, b)?.checked_div(a)
    }
}

/// Token1 between two prices, for liquidity `l`.
#[inline]
fn amount1(a: U256, b: U256, l: U256, up: bool) -> Option<U256> {
    let difference = a.abs_diff(b);
    if up {
        mul_div_up(l, difference, Q96)
    } else {
        mul_div(l, difference, Q96)
    }
}

/// Price after `amount` of the input token.
#[inline]
fn next_price(price: U256, l: U256, amount: U256, zero_for_one: bool) -> Option<U256> {
    if !zero_for_one {
        let next = price.checked_add(mul_div(amount, Q96, l)?)?;
        return (next <= U256::from(U160::MAX)).then_some(next);
    }
    let numerator: U256 = l << 96;
    let denominator = amount
        .checked_mul(price)
        .and_then(|product| numerator.checked_add(product));
    match denominator {
        Some(denominator) => mul_div_up(numerator, price, denominator),
        None => div_up(numerator, (numerator / price).checked_add(amount)?),
    }
}

/// An initialized tick.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Tick {
    /// Its index, a multiple of the pool's spacing.
    pub index: i32,
    /// Liquidity added when the price crosses it upwards.
    pub net: i128,
    /// Liquidity of all positions that end here. The tick exists while it isn't zero.
    pub gross: u128,
}

/// A pool's state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pool {
    /// Fee in millionths of the input.
    pub fee: u32,
    /// Distance between usable ticks.
    pub spacing: i32,
    /// Square root of the price as Q96.
    pub sqrt_price: U256,
    /// Current tick.
    pub tick: i32,
    /// Liquidity in range.
    pub liquidity: u128,
    /// Initialized ticks in ascending order.
    pub ticks: Vec<Tick>,
    /// Ticks for which `ticks` is complete. A swap that would leave this range has no result.
    pub known: (i32, i32),
}

/// Result of a swap.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Swap {
    /// Input used, with the fee. Less than offered only if the price limit was reached.
    pub amount_in: U256,
    /// Output.
    pub amount_out: U256,
    /// Price afterwards.
    pub sqrt_price: U256,
    /// Liquidity in range afterwards.
    pub liquidity: u128,
}

struct Next {
    tick: i32,
    net: Option<i128>,
}

impl Pool {
    /// `TickBitmap.nextInitializedTickWithinOneWord`, on the sorted list. `at` is the number of
    /// ticks at or below the current one.
    #[inline]
    fn next(&self, tick: i32, at: usize, zero_for_one: bool) -> Next {
        let compressed = tick.div_euclid(self.spacing);
        let (edge, candidate) = if zero_for_one {
            let edge = (compressed >> 8 << 8) * self.spacing;
            (edge, at.checked_sub(1).map(|i| self.ticks[i]))
        } else {
            let edge = ((compressed + 1) | 255) * self.spacing;
            (edge, self.ticks.get(at).copied())
        };
        match candidate {
            Some(t) if (zero_for_one && t.index >= edge) || (!zero_for_one && t.index <= edge) => {
                Next {
                    tick: t.index,
                    net: Some(t.net),
                }
            }
            _ => Next {
                tick: edge,
                net: None,
            },
        }
    }

    /// Swaps `amount_in` without a price limit, as `FlashExecutor` does. `None` if the pool would
    /// revert or the swap leaves the known ticks.
    pub fn swap(&self, zero_for_one: bool, amount_in: U256) -> Option<Swap> {
        if amount_in.is_zero() || amount_in.bit(255) {
            return None;
        }
        let limit = if zero_for_one {
            MIN_SQRT_PRICE + U256::ONE
        } else {
            MAX_SQRT_PRICE - U256::ONE
        };
        let fee = U256::from(self.fee);
        let (mut price, mut tick, mut liquidity) = (self.sqrt_price, self.tick, self.liquidity);
        let mut at = self.ticks.partition_point(|t| t.index <= tick);
        let (mut remaining, mut out) = (amount_in, U256::ZERO);
        while !remaining.is_zero() && price != limit {
            let next = self.next(tick, at, zero_for_one);
            let next_tick = next.tick.clamp(-MAX_TICK, MAX_TICK);
            let border = sqrt_price_at(next_tick)?;
            let target = if zero_for_one {
                border.max(limit)
            } else {
                border.min(limit)
            };
            let l = U256::from(liquidity);
            let less_fee = mul_div(remaining, FEE_UNITS - fee, FEE_UNITS)?;
            let input = |to: U256| {
                if zero_for_one {
                    amount0(to, price, l, true)
                } else {
                    amount1(price, to, l, true)
                }
            };
            let to_target = input(target)?;
            let reached = less_fee >= to_target;
            let new = if reached {
                target
            } else {
                next_price(price, l, less_fee, zero_for_one)?
            };
            out += if zero_for_one {
                amount1(new, price, l, false)?
            } else {
                amount0(price, new, l, false)?
            };
            // Without reaching the target the whole rest is used: what isn't input is fee.
            remaining = if new == target {
                let used = if reached { to_target } else { input(new)? };
                remaining
                    .checked_sub(used)?
                    .checked_sub(mul_div_up(used, fee, FEE_UNITS - fee)?)?
            } else {
                U256::ZERO
            };
            if new == border {
                if next_tick < self.known.0 || next_tick > self.known.1 {
                    return None;
                }
                if let Some(net) = next.net {
                    liquidity =
                        liquidity.checked_add_signed(if zero_for_one { -net } else { net })?;
                    at = if zero_for_one { at - 1 } else { at + 1 };
                }
                tick = if zero_for_one {
                    next_tick - 1
                } else {
                    next_tick
                };
            }
            price = new;
        }
        Some(Swap {
            amount_in: amount_in - remaining,
            amount_out: out,
            sqrt_price: price,
            liquidity,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prices_match_the_constants_of_the_contract() {
        assert_eq!(sqrt_price_at(-MAX_TICK), Some(MIN_SQRT_PRICE));
        assert_eq!(sqrt_price_at(MAX_TICK), Some(MAX_SQRT_PRICE));
        assert_eq!(sqrt_price_at(0), Some(Q96));
        assert_eq!(sqrt_price_at(MAX_TICK + 1), None);
    }
}
