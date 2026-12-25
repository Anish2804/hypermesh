# Backtester and paper engine (Phase 8)

The strategy trades the price gap between Binance and a Uniswap v3 pool, in simulation only (ADR-0028). The same rules exist
three times: C++ (`cpp/backtester`, fast), Rust (`hm-paper`, live data) and Python (`ml/reference`, written for clarity). They must
give **the same fills to the last unit**.

## Units
Prices and money are integers in 1e-8 USDC, ETH amounts in 1e-8, rates in ppm. Every division rounds toward zero.
`value(price, qty) = price * qty / 1e8`. `ppm(x, rate) = x * rate / 1e6`.

## Clock
Ethereum slots start at `T = 11 s + 12 s * k`. An event is processed before everything with a later time. For equal times, the
clock's step comes first, so a decision only sees **strictly earlier** events. Each slot has three steps:
| Step | Time | What happens |
|---|---|---|
| look | `T + block_delay - cex_latency` | Remember the last trade price: that is what the bot knows when it decides |
| decide | `T + block_delay` | Settle the pending pool order, then maybe send a new one for the next block |
| hedge | `T + block_delay + cex_latency` | The order on Binance arrives and fills |

Nothing happens before a trade, a pool state and a gas price are known. Steps after `end - 24 s` don't send new pool orders.

## Decide
1. **Settle.** The order was in the block at `T`. Its place in the block is unknown, so it gets the worse of the pool prices before
   and after that block, and the smaller depth. If the result is worse than its limit, it reverts and pays gas anyway.
   A filled order starts a hedge, and nothing new is sent in this slot.
2. **Stop** for good if the loss limit or the limit of reverts in a row is reached.
3. **Edge** of selling (`dir = 1`) or buying (`dir = -1`) `size` ETH in the pool and doing the opposite on Binance:
   `impact = size * 50 / depth`, `exec = price - dir * ppm(price, impact)`, then `exec -= dir * ppm(exec, pool_fee)`,
   `edge = dir * (exec - cex) * 1e6 / cex - cex_fee - slippage - gas * 1e6 / value(cex, size)`.
4. Try `dir = 1`, then `-1`. The order is sent if the position stays within its limit and `edge >= entry`, or `edge >= exit` if it
   makes the position smaller. Its limit is `exec - dir * ppm(exec, tolerance)`. No order if `impact > 20,000`.

`gas = gas_units * (base_fee + priority_fee) * cex / 1e18`.

## Hedge
With an order book: take levels up to `last trade price * (1 + dir * max_book_slippage)`. What doesn't fill is tried again in the
next slot. Without a book (history has none): everything fills at `last price + dir * ppm(last price, slippage)`.
The fee is `ppm(value, cex_fee)`.

## End
An open position (more ETH on one venue, less on the other) is charged the cost of closing it: both fees, slippage and gas.

## What the model leaves out
- The pool's depth is taken as constant for the size of one trade; it doesn't cross ticks.
- Competition: other bots want the same gap. The worse-price rule covers a part of that.
- Holding inventory on two venues: the price risk of the starting inventory isn't counted.
- Missed slots, Binance outages, withdrawal stops and taxes.
