# Protocol invariants and the tests that prove them

EVM column: Phase 1 (Foundry). Solana column: Phase 2 (LiteSVM; test paths are in
`contracts/solana/tests/tests/integration/`). Sui: Phase 3.
Invariant campaign at CI depth: 1,000 runs × depth 64 (64,000 handler calls), 0 violations
(dev laptop and CI, 2026-12-13). Fuzz: 10,000 runs per property.

| # | Invariant | EVM proof | Solana | Sui |
|---|---|---|---|---|
| INV-1 | Escrow solvency: escrow balance = Σ input of Open/Claimed intents | `invariant_escrowSolvency`, `testFuzz_openClaimSettle_conservesFunds` | `stateful_fuzz` INV-1, `escrow_lifecycle::conservation_across_many_lifecycles` | Phase 3 |
| INV-2 | An intent settles at most once / reaches one terminal state once | `invariant_singleTerminalState`, `test_settle_rejectsDuplicateSettlement` | `stateful_fuzz` (model status check), `escrow_negative::settle_rejects_unclaimed_and_duplicate` | Phase 3 |
| INV-3 | Refund only after deadline (+ grace when claimed) | `invariant_noEarlyRefund`, `testFuzz_refundTiming_*` | `stateful_fuzz` (model rejects early refunds), `escrow_negative::refund_timing_and_status`, `…refund_claimed_timing_and_status` | Phase 3 |
| INV-4 | Attestation replay across intents / escrows / chains is impossible; below-threshold never settles; unbonded solvers can't claim | `invariant_noReplayForgeryOrUnbondedClaim`, `test_settle_rejectsAttestationFor{AnotherIntent,AnotherEscrow}`, `test_settle_rejectsAttestationSignedForAnotherChain`, `testFuzz_attesterSubsets` | `stateful_fuzz` (forged terms + replayed attestations never settle), `escrow_negative::settle_rejects_wrong_target`, `…bad_attestations`; cross-chain in Phase 4 | Phase 4 |
| INV-5 | Bond conservation: registry balance = Σ(stake + pending); locked ≤ stake; Σ locked = active bonds × bond | `invariant_bondConservation` | `stateful_fuzz` INV-5, `registry::withdrawal_cannot_touch_locked_bond` | Phase 3 |
| INV-6 | No fund creation or loss | `invariant_noFundCreation` | `stateful_fuzz` INV-6 (mint supply) | Phase 3 |
| INV-7 | A compromised minority of attesters can't settle | `test_settle_minorityCompromiseCannotSettle`, constructor majority rule (`testFuzz_committeeShape`) | `escrow_negative::settle_rejects_bad_attestations` (2 of 5), majority rule in `initialize_validates_parameters` | n/a |
| INV-8 | Signatures are non-malleable; tampered orders are rejected | `testFuzz_highSRejected`, `testFuzz_tamperedOrderRejected` | `escrow_negative::settle_rejects_high_s`, `…open_rejects_mismatched_intent_id` | Phase 3 |
