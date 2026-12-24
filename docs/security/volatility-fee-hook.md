# VolatilityFeeHook: threat notes

Contract: `contracts/evm/src/defi/VolatilityFeeHook.sol`. Not audited.

The hook raises the LP fee from 0.05% by 0.0025% for every tick the price has moved in this block, plus what is left of
earlier movement, up to 1%. Earlier movement fades to nothing within 10 minutes without a swap.

| Threat | What limits it | Evidence |
|---|---|---|
| Someone else calls the hook to change its state | Only the PoolManager can | `test_onlyPoolManagerCanCall` |
| The hook takes or blocks funds | It holds none, returns no delta and has no liquidity permissions, so LPs can always withdraw | Constructor checks the address bits; `test_rejectsAddressWithOtherPermissions` |
| An owner changes fees | There is no owner and no setting | By construction |
| Pool created with a static fee, so the hook has no effect | `beforeInitialize` rejects it | `test_rejectsStaticFee` |
| Moving the price to make others pay more | The attacker pays swap fees both ways, including the fee it raised. The fee is capped at 1% and fades | `test_feeIsCapped`, `test_feeDecaysToBase` |
| A user pays more than the interface showed | `currentFee` returns the exact fee for the current state. A swap in between can raise it, so interfaces need the usual minimum output | `testFuzz_feeStaysInBoundsAndMatchesTheQuote` |
| Splitting a large swap to dodge the fee | Movement within the block counts at once, so later parts pay more. The first part pays only for earlier movement | `test_movementRaisesTheFeeWithinTheBlockAndForBothDirections` |
| Overflow | Ticks are bounded by v4, stored movement is capped | Fuzz, 10,000 runs in CI |

## Accepted
- **The first swap of a move is cheap.** The fee is set before the swap, so an arbitrageur's single large swap pays for
  earlier movement only. The hook recovers part of the loss to arbitrage, not all of it. How much is not measured.
- **The parameters are not tuned.** 0.05%, 0.0025% per tick and 10 minutes are starting values. Phase 8 can test them on
  historical swaps.
- Within one block, `block.timestamp` identifies the block. A chain with several blocks per second would treat them as one.
