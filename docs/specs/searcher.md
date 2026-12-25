# Searcher (Phase 7)

Finds price gaps between Uniswap v2 and v3 pools of one token pair and closes them with `FlashArbRouter`, on test
networks only. Decisions: ADR-0027. Rules it can't break: ADR-0001 (no mainnet execution), ADR-0002 (no front-running
or sandwiching).

## From block to trade
| Step | Crate | What it does |
|---|---|---|
| 1. Read | `hm-ingest` | Loads each pool once: reserves, or price, liquidity and **all** ticks (`PoolLens.sol` through `eth_call`) |
| 2. Normalize | `hm-normalizer` | Raw JSON log → fixed-size `Update`, without heap allocations |
| 3. Track | `hm-strategies::market` | Applies updates in chain order; asks for a reload when something doesn't fit |
| 4. Detect | `hm-strategies::arbitrage` | Best trade size through every pair of pools that includes a changed one |
| 5. Simulate | `hm-evm-sim` | Runs the real router and pools in revm on the state of that block |
| 6. Check | `hm-risk` | Size, base fee, profit after gas, total loss, failures in a row, kill file |
| 7. Send | `hm-executor` | Signs for chain ids 31337 and 11155111 only |

`hm-searcher` connects them. It reads the logs of each new block by block hash, so a reorg can't mix two blocks. It acts
only on blocks that exist and never subscribes to pending transactions.

## Rules
- **Simulation decides.** A trade is sent only if revm gives exactly the profit the pool math found. The contract also
  reverts unless the profit covers the gas.
- **One trade at a time.** The next search starts when the market includes the block of the last trade.
- **Reorg:** if a block's parent isn't the last block handled, all pools are loaded again and the nonce is read again.
- **Bundles hold only our own transactions.** `Bundle::new` recovers every signer and refuses anyone else's transaction, so
  a sandwich can't be written down (tests in `hm-executor`).
- **Limits stop trading for good** after too many failures or too much gas lost; the kill file stops it while it exists.

## Pool math
- **v2:** the pair's own formula. **v3:** port of `UniswapV3Pool.swap` for exact input, including its stops at the edges of
  tick bitmap words, because every stop rounds.
- **Search:** the marginal price gets worse with size, so the profit has one peak. Sizes double until the profit falls, then the
  range narrows. If the smallest size (1 USDC) loses, there is no trade.
- **Raydium** (`hm-svm-sim`): quotes for its constant-product pools from account data. Read-only; nothing trades on Solana.

## How it is checked
| Check | Against | Where |
|---|---|---|
| At least 10,000 v2 quotes and 10,800 v3 swaps, random pools, 4 fee tiers | bytecode of the mainnet pools in revm | `hm-evm-sim/tests` |
| At least 10,000 Raydium swaps, random balances and fees, plus the cases it refuses | the mainnet program in LiteSVM | `contracts/solana/tests` |
| State after 100 real blocks of logs (962 updates) | the chain's state, every tick | `hm-strategies/tests` |
| Every decision in those blocks | brute force over about 150 sizes per pool pair | `hm-strategies/tests` |
| Whole path, two reorgs, database | the node | `scripts/searcher.sh` |

`scripts/searcher.sh` starts Anvil with recorded mainnet state after block 26,564,083 (SIMULATED). The searcher first takes the
gaps that block really left. Then a test account moves the price with its own funds (INDUCED, ADR-0015), and reorgs undo
trades. At the end the owner's balance must equal the profits in the events, the searcher's market must equal a fresh load,
and TimescaleDB must hold exactly the chain's events.

## What the recorded window shows
Of 98 real blocks with changes, 67 end with some gap between these five pools before gas, 24 with $1 or more and 7 with $10
or more (largest $220). An arbitrage costs roughly $6 at that window's gas price. These are gaps that were visible after a
block, not profits: on mainnet others compete for them in the next block, and this project doesn't trade there.

## Not covered
- Liquidations: `LiquidationVault` exists and is tested on a fork (Phase 5), but the searcher doesn't look for them.
- Private relays: the Flashbots Sepolia relay didn't answer on 2026-12-25, and Jito isn't implemented. Bundles go out as
  normal transactions.
- Uniswap v4 pools (the router supports them), paths of more than two pools, exchange (CEX) feeds.
- Running on Sepolia: allowed by the code, never tried. The router isn't deployed there.
