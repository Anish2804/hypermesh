# Threat model (STRIDE)

> Status: Phase 2: T1–T7 have EVM mitigations with tests, T1–T5 and T7 also on Solana, and T11 is covered (✅).
> Others are filled in as their phase lands.
> Previously: Phase 0 skeleton. Each threat gets a mitigation **and** either a test that proves it or an
> explicitly accepted residual risk, filled in during the phase that builds the component.

Assets: escrowed user funds; solver bonds; attester keys; searcher keys (fork/test funds only);
pipeline data integrity; model integrity.
Trust boundaries: user wallet ↔ origin chain; destination chain ↔ attesters; attesters ↔ relayer ↔
origin chain; external RPC / CEX feeds ↔ ingest; Kafka ↔ sinks; API ↔ browser.

| # | Threat | STRIDE | Component | Mitigation (planned) | Test / residual risk | Phase |
|---|---|---|---|---|---|---|
| T1 | Cross-chain / cross-intent attestation replay | Spoofing, Tampering | SettlementVerifier, IntentEscrow | EIP-712 domain binds chainId + verifier; Fill binds escrow, intentId, solver, destination tx; intent can't leave a terminal state | ✅ EVM: `test_settle_rejectsAttestationFor{AnotherIntent,AnotherEscrow}`, `test_settle_rejectsAttestationSignedForAnotherChain`, INV-4 (64k invariant calls) | 1 (EVM) · 4 (cross-chain) |
| T2 | Attester collusion / key compromise | Spoofing | SettlementVerifier | Strict-majority M-of-N (2t > n enforced), sorted unique signers, timelocked rotation (≥ 1 h, 2 d in tests) | ✅ minority: `test_settle_minorityCompromiseCannotSettle`, `testFuzz_attesterSubsets`, `test_rotation_timelockFlow`. **Residual:** a colluding majority can attest a fake fill (trusted-committee model, ADR-0005) | 1, 4 |
| T3 | Malicious solver: wrong amount/recipient/token, late fill | Tampering | IntentEscrow, SolverRegistry | Terms checked against attested fill; attested violations slash the bond to the user | ✅ EVM: `test_settle_rejectsEachTermViolation`, `test_reportInvalidFill_slashesAndRefunds`, `testFuzz_fillTermsBoundary`; attester-side verification in Phase 4 | 1, 4 |
| T4 | Double-claim of a fill / double settlement | Spoofing | IntentEscrow | Fill bound to intentId + solver; one terminal transition per intent | ✅ `test_settle_rejectsDuplicateSettlement`, INV-2. Not slashable (revert), see docs/specs/slashing.md | 1 |
| T5 | Bond evasion (withdraw during active intent) | Repudiation | SolverRegistry | Locked bond excluded from withdrawable stake; cooldown; pending withdrawals not bondable | ✅ `test_requestWithdrawal_cannotTouchLockedBond`, INV-5 | 1 |
| T6 | Front-running of intents / claim griefing | Tampering, DoS | IntentEscrow | Optional `exclusiveSolver`; a griefing claimer must lock a bond and is slashed on timeout; user can't cancel after a claim (protects solvers) | ✅ `test_claim_exclusiveSolver`, `test_refund_claimedSlashesAfterGrace`. **Residual:** an open (non-exclusive) intent can be claimed by a bonded griefer, delaying the user until deadline + grace (compensated by the bond) | 1 |
| T7 | Signature malleability / EIP-712 mistakes / tampered orders | Spoofing | IntentEscrow, Verifier | OZ ECDSA (low-s, length checks), ERC-1271 support, independent digest recomputation in tests, Permit2 witness binding | ✅ `testFuzz_highSRejected`, `testFuzz_tamperedOrderRejected`, `test_open_intentIdIsEip712DigestBoundToChainAndEscrow`, `test_openWithPermit2_revertsWhenWitnessDiffers` | 1 |
| T8 | Stale / forged price input | Tampering | Strategies, hooks | Sequence numbers, staleness bounds, multi-source checks | unit | 5, 7 |
| T9 | Flash-loan manipulation of hooks / oracles | Tampering | v4 hooks | TWAP over manipulable spot, bounded fees | fork tests | 5 |
| T10 | Hook permission misconfiguration | Elevation | v4 hooks | Address-bit permission checks in tests | unit | 5 |
| T11 | Solana missing signer / owner / account confusion / arbitrary CPI / init front-running | Spoofing, Elevation | Solana programs | Typed Anchor accounts (owner + discriminator), PDA seeds with stored bumps, `has_one`/address constraints, token mint/owner constraints, `Program<T>` CPI targets, upgrade-authority-gated init, duplicate-mutable rejection | ✅ per-account checklist docs/security/solana-account-validation.md, each row mapped to a negative test (60 LiteSVM tests + model-based fuzz) | 2 |
| T12 | Move capability leak | Elevation | Sui modules | Capabilities without `store`/`copy`; one-time witness patterns | negative tests + prover specs | 3 |
| T13 | Reorg-driven double processing | Tampering | Indexer / sinks | Linked blocks, rollback messages, position stored with the data | ✅ `hm-pipeline-e2e`: reorgs up to 40 blocks with crashes, audited against the chain | 6 |
| T14 | Kafka poison messages | DoS | Consumers | Schema and content checks shared by all readers, `dead_letters`, gap alarm and `--rewind-to` | ✅ `hm-pipeline-e2e`: bad and lost messages | 6 |
| T15 | RPC / node failure or lying RPC | DoS, Tampering | Ingest, attesters | Multiple endpoints, finality checks, health gating | chaos tests | 4, 11 |
| T16 | Searcher key compromise | Info disclosure | Executor | Fork/test funds only; chain-id allowlist (ADR-0001); keys only in .env; the router pays its owner and has no arbitrary calls | `hm-executor` tests for the allowlist and foreign transactions | 7 |
| T17 | ML data poisoning / drift | Tampering | ML | Input validation, drift monitor, fallback to baseline | drift alert test | 9 |
| T18 | Backtest overfitting / look-ahead | Repudiation | Backtester | Walk-forward, no-look-ahead tests, deflated Sharpe, settings fixed in git before the first test run | `NoLookAhead` tests, `scripts/backtest.sh` | 8 |
| T19 | Secret leakage via repo or logs | Info disclosure | All | gitleaks in CI, `.gitignore`, structured logging without secrets | security.yml | 0 |

Additional Phase 1 threat: **fee-on-transfer / rebasing input tokens** breaking solvency. Mitigated by the token allow-list and an exact balance-delta check (✅ `test_open_rejectsFeeOnTransferToken`).

Phase 2 (Solana) notes: T1/T4 replay is blocked by intent PDAs that are never closed (ADR-0019 §5). T3/T5 slashing goes through the registry, which only the escrow authority PDA can call (`registry_bond_instructions_reject_direct_callers`). T7 malleability is blocked by an explicit low-s check, because the `secp256k1_recover` syscall does not enforce it (`settle_rejects_high_s`).
