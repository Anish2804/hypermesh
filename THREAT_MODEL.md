# Threat model (STRIDE)

> Status: Phase 0 skeleton. Each threat gets a mitigation **and** either a test that proves it or an
> explicitly accepted residual risk, filled in during the phase that builds the component.

Assets: escrowed user funds; solver bonds; attester keys; searcher keys (fork/test funds only);
pipeline data integrity; model integrity.
Trust boundaries: user wallet ↔ origin chain; destination chain ↔ attesters; attesters ↔ relayer ↔
origin chain; external RPC / CEX feeds ↔ ingest; Kafka ↔ sinks; API ↔ browser.

| # | Threat | STRIDE | Component | Mitigation (planned) | Test / residual risk | Phase |
|---|---|---|---|---|---|---|
| T1 | Cross-chain / cross-intent attestation replay | Spoofing, Tampering | SettlementVerifier | Domain separation: chainId, escrow, intentId, dest chain, nonce, deadline in every signed message; settle-once state | invariant + fuzz tests | 1, 4 |
| T2 | Attester collusion / key compromise | Spoofing | Committee | M-of-N threshold, separate keys, timelocked rotation | residual: majority collusion can steal (documented) | 1, 4 |
| T3 | Malicious solver: wrong amount/recipient, late fill | Tampering | Solver / attester | Attesters check fill against intent at finality; objective slashing | adversarial E2E cases | 4 |
| T4 | Double-claim of one fill for two intents | Spoofing | Verifier | Fill reference bound to intentId; consumed-fill set | E2E duplicate fill test | 4 |
| T5 | Bond evasion (withdraw during active intent) | Repudiation | SolverRegistry | Per-intent bond lock + withdrawal cooldown | invariant: bond conservation | 1 |
| T6 | Front-running of intents / solver griefing | Tampering, DoS | IntentEscrow | Exclusivity window, bonded acceptance, deadline refund | unit + fuzz | 1 |
| T7 | Signature malleability / EIP-712 mistakes | Spoofing | IntentEscrow | OZ ECDSA (low-s), typed hash tests vs reference vectors | fuzz | 1 |
| T8 | Stale / forged price input | Tampering | Strategies, hooks | Sequence numbers, staleness bounds, multi-source checks | unit | 5, 7 |
| T9 | Flash-loan manipulation of hooks / oracles | Tampering | v4 hooks | TWAP over manipulable spot, bounded fees | fork tests | 5 |
| T10 | Hook permission misconfiguration | Elevation | v4 hooks | Address-bit permission checks in tests | unit | 5 |
| T11 | Solana missing signer / owner / account confusion / arbitrary CPI | Spoofing, Elevation | Solana programs | Anchor constraints, discriminators, PDA seeds with domain separation, CPI program-id checks | per-instruction checklist + negative tests | 2 |
| T12 | Move capability leak | Elevation | Sui modules | Capabilities without `store`/`copy`; one-time witness patterns | negative tests + prover specs | 3 |
| T13 | Reorg-driven double processing | Tampering | Indexer / sinks | Confirmation depth, reorg control events, idempotent keyed upserts | reorg replay suite | 6 |
| T14 | Kafka poison messages | DoS | Consumers | Schema validation, DLQ with replay tooling | DLQ test | 6 |
| T15 | RPC / node failure or lying RPC | DoS, Tampering | Ingest, attesters | Multiple endpoints, finality checks, health gating | chaos tests | 4, 11 |
| T16 | Searcher key compromise | Info disclosure | Executor | Fork/test funds only; chain-id allowlist (ADR-0001); keys only in .env | unit test for allowlist | 7 |
| T17 | ML data poisoning / drift | Tampering | ML | Input validation, drift monitor, fallback to baseline | drift alert test | 9 |
| T18 | Backtest overfitting / look-ahead | Repudiation | Backtester | Walk-forward, no-look-ahead tests, deflated Sharpe | tests | 8 |
| T19 | Secret leakage via repo or logs | Info disclosure | All | gitleaks in CI, `.gitignore`, structured logging without secrets | security.yml | 0 |
