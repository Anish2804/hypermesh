# Solver bonds and slashing: spec

- Solvers stake `stakeToken` (≥ `minStake`). Claiming an intent locks `bondPerIntent` from free stake.
- Withdrawals: `requestWithdrawal` moves **free** stake (never locked bond) into a pending amount that
  can be withdrawn after `withdrawalCooldown`. Pending amounts can't be bonded or slashed.
- A bond is **released** on a valid settlement (and `successfulFills++`).
- A bond is **slashed** (sent to the intent's user as compensation, `slashes++`) only on these
  objective, on-chain-checkable conditions:

| Reason | Evidence | Path |
|---|---|---|
| `FailedToFill` | The solver claimed the intent, and no valid fill was settled by `fillDeadline + settlementGrace` | `refund` of a Claimed intent |
| `InvalidFill` | An M-of-N committee attestation of a fill **by this solver for this intent** that violates a term (wrong domain/token/recipient, output below minimum, fill after deadline) | `reportInvalidFill` |

**Not slashable, by design:** a double-claim attempt (settling an already-settled intent, or reusing
another intent's attestation) **reverts** and can't move funds. A revert can't also slash (the state change would be
rolled back), so these attempts are rejected rather than punished. This is tested (`test_settle_rejectsDuplicateSettlement`,
`test_settle_rejectsAttestationForAnotherIntent`, invariant INV-4).
