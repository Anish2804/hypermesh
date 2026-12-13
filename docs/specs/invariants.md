# Protocol invariants and the tests that prove them

EVM column: Phase 1 (Foundry). Solana / Sui columns are filled in Phases 2–4.
Invariant campaign at CI depth: 1,000 runs × depth 64 (64,000 handler calls), 0 violations
(dev laptop and CI, 2026-12-13). Fuzz: 10,000 runs per property.

| # | Invariant | EVM proof | Solana | Sui |
|---|---|---|---|---|
| INV-1 | Escrow solvency: escrow balance = Σ input of Open/Claimed intents | `invariant_escrowSolvency`, `testFuzz_openClaimSettle_conservesFunds` | Phase 2 | Phase 3 |
| INV-2 | An intent settles at most once / reaches one terminal state once | `invariant_singleTerminalState`, `test_settle_rejectsDuplicateSettlement` | Phase 2 | Phase 3 |
| INV-3 | Refund only after deadline (+ grace when claimed) | `invariant_noEarlyRefund`, `testFuzz_refundTiming_*` | Phase 2 | Phase 3 |
| INV-4 | Attestation replay across intents / escrows / chains is impossible; below-threshold never settles; unbonded solvers can't claim | `invariant_noReplayForgeryOrUnbondedClaim`, `test_settle_rejectsAttestationFor{AnotherIntent,AnotherEscrow}`, `test_settle_rejectsAttestationSignedForAnotherChain`, `testFuzz_attesterSubsets` | Phase 4 | Phase 4 |
| INV-5 | Bond conservation: registry balance = Σ(stake + pending); locked ≤ stake; Σ locked = active bonds × bond | `invariant_bondConservation` | Phase 2 | Phase 3 |
| INV-6 | No fund creation or loss | `invariant_noFundCreation` | Phase 2 | Phase 3 |
| INV-7 | A compromised minority of attesters can't settle | `test_settle_minorityCompromiseCannotSettle`, constructor majority rule (`testFuzz_committeeShape`) | n/a | n/a |
| INV-8 | Signatures are non-malleable; tampered orders are rejected | `testFuzz_highSRejected`, `testFuzz_tamperedOrderRejected` | Phase 2 | Phase 3 |
