# Can a slow trader arbitrage Binance against Uniswap?

**No, not with these costs and this speed.** BACKTEST, simulated fills, not a promise of anything. Rules: docs/specs/backtester.md.
Reproduce: `scripts/backtest.sh`. Full numbers: `benchmarks/market/report.json`.

## Setup
- **Data:** 30 November to 20 December 2026. 8.32 million Binance ETHUSDC trades and 161,730 swaps of the Uniswap v3 USDC/WETH
  0.05% pool, with each block's base fee.
- **Idea:** when the pool is more expensive than Binance after all costs, sell ETH there and buy it on Binance, or the other way
  round. Close the position when the gap turns.
- **Costs:** Binance 0.10%, pool 0.05%, slippage 0.01%, 150,000 gas at the base fee plus 1 gwei.
- **Speed:** a block is seen 4 s after its time, and the order lands in the next block, at the worse of the prices around it.
- **Choice of settings:** 60 combinations, fixed in commit `c1bf6ae` before the first run on test days. Each is tried on 7 days, and the
  best Sharpe ratio trades the next 2 days. If nothing made money, nothing is traded.

## Out-of-sample result, 14 days
| | |
|---|---|
| Trades | 0 (2 orders sent, both reverted) |
| Profit | -0.63 USDC (gas) on 66,180 USDC of capital |
| Sharpe, Sortino | negative; without trades they say nothing |
| Hit rate, profit factor | undefined, no trades |
| Probability that the Sharpe ratio beats luck (deflated, 60 trials) | 0.0% |

In 6 of 7 periods no setting made money in training. The exception had 22 trades and +104 USDC in training, all of it from 4 and 5 December, in the
crash of 3 to 5 December, when ETH lost about a quarter and gas reached 367 gwei. It made nothing afterwards.

**Costs doubled, same choices** (few orders, so little to see)
| Assumed | Fees ×2 | Slippage ×2 | Latency ×2 | Gas ×2 |
|---|---|---|---|---|
| -0.63 | -0.41 | -0.63 | -0.41 | -1.27 |

## Why
How often was there something to earn with 2 ETH after all costs, when the bot looked?
| | Slots | With an edge | Edge still there one slot later |
|---|---|---|---|
| Crash week (training) | 50,399 | 881 (1.7%) | 446 (51%) |
| Test days | 100,798 | 326 (0.3%) | 17 (5%) |

In normal markets others close the gap within one block, and an order that arrives with the next block finds nothing. That is why orders
revert. During the crash the gap stayed open for minutes: either the others hit their limits too, or trading it was riskier
than this model knows.

## Exploratory, after seeing the test days
Not evidence, only a hint at what matters. With a Binance fee of 0.05% the result is -21 USDC, with no fee at all -43 USDC. So speed is
the problem, not the fee.

## What could be wrong
- Three weeks with one crash are a small sample.
- The backtest has no order book for Binance, because no free history exists. The paper engine uses the live one.
- Real arbitrageurs pay for a place at the top of the block. The model has no such option.
- See "What the model leaves out" in the specification.
