# HyperMesh plan

Phases run in strict order. A phase is complete only when: implemented, tests green, committed and
merged via PR, `docs/SCORECARD.md` rows filled (or explicitly "not yet measured"), CLAUDE.md updated,
tag `phase-N-complete` pushed, and the reviewer has said **"go"** for the next phase.

Legend: `[ ]` not started · `[~]` in progress · `[x]` done.

## Phase 0: Foundation `[x]` (tag phase-0-complete)
- [x] Monorepo skeleton per brief §3 (deviations recorded as ADRs)
- [x] CLAUDE.md, PLAN, DECISIONS, SCORECARD, ENVIRONMENT, BENCHMARK_PLAN, BENCHMARKS
- [x] Toolchain installer (user space) and pinned versions
- [x] docker compose with profiles `lite` (default) / `data` / `sui` / `full`, unique ports/names
- [x] CI skeleton: 9 workflows with path filters
- [x] DESIGN_SYSTEM.md and design tokens (CSS variables and Tailwind theme)
- **Gate:** fresh clone → `make up` brings the lite stack up healthy and `scripts/smoke.sh lite`
  passes, verified locally and in CI (`e2e.yml` job `stack-smoke`). Every toolchain builds its empty scaffold.

## Phase 1: EVM intent core `[x]` (tag phase-1-complete)
IntentEscrow (EIP-712 orders, Permit2 funding, states Open/Filled/Refunded/Cancelled), SolverRegistry
(stake, per-intent bond, cooldown, reputation, objective slashing), SettlementVerifier (M-of-N
domain-separated attestations, timelocked committee rotation), mocks.
- **Gate:** create / cancel / refund / settle with mock attestations; unit tests for every function and
  revert; fuzz (amounts, deadlines, signature malleability, attester sets); invariants (solvency,
  settle-at-most-once, refund-after-deadline-only, bond conservation, no fund creation, cross-chain
  replay impossible) green at CI depth (fuzz ≥ 10k, invariants ≥ 1k runs × depth ≥ 50); coverage
  ≥ 95% on core; Slither + Aderyn 0 high/medium; gas snapshot committed.

## Phase 2: Solana programs `[x]` (tag phase-2-complete)
Anchor `intent_escrow` + `solver_registry`; Pinocchio variant of the hottest instruction.
- **Gate:** 100% instruction coverage with negative tests for every constraint; account-validation
  checklist per instruction (docs/security); Trident (or documented equivalent) fuzz campaign running;
  CU table Anchor vs Pinocchio with methodology.

## Phase 3: Sui Move `[x]` (tag phase-3-complete)
`intent_escrow`, `solver_registry`, `orderbook` (price-time priority, partial fills, cancel, fees).
- **Gate:** `sui move test` with coverage report; negative tests for every abort code; prover specs
  run with an honest verified/unverified list.

## Phase 4: Cross-chain settlement `[x]` (FIRST MAJOR MILESTONE, MVP CUT 1)
Relayer, 3 attesters (separate keys), reference solver plus bad-solver mode, SDK/CLI, basic intent explorer.
- **Gate:** automated E2E: EVM→Solana filled+settled; EVM→Sui filled+settled; timeout refund;
  duplicate fill rejected; replayed attestation rejected; unbonded solver rejected; bad solver slashed;
  attester minority compromise cannot settle. ≥ 200 scripted intents with fault injection,
  ≥ 100 adversarial cases, 100% rejection / refund correctness.
- **Result:** gate met on local chains (`hm-e2e`, docs/SCORECARD.md XC-3..6). Testnet latency (XC-1, XC-2)
  was measured after Phase 5 on Sepolia, Solana devnet and Sui testnet (ADR-0025).

## Phase 5: DeFi modules `[x]`
Uniswap v4 hook(s), FlashArbRouter, LiquidationVault, fork tests at a pinned block.
- **Gate:** arbitrage and liquidation execute on a mainnet fork with profit-or-revert; hook threat notes.

## Phase 6: Data pipeline `[x]`
Rust indexer → Kafka (KRaft + schema registry) → TimescaleDB / Redis sinks, DLQ, backfill.
- **Gate:** reorg replay suite (depth 1..N) → 0 duplicates / 0 gaps; idempotent replay → identical
  state; consumer crash/resume → 0 loss; end-to-end latency measured (laptop = dev numbers only).
- **Result:** gate met (`hm-pipeline-e2e`, docs/SCORECARD.md DP-1..7; docs/specs/pipeline.md). The three testnets are indexed
  and match the recorded testnet run.

## Phase 7: Searcher `[x]` (SECOND MAJOR MILESTONE, MVP CUT 2)
Normalizer, revm + SVM simulation, strategies (allowed set only), bundle builder, fork/testnet executor, risk.
- **Gate:** real cross-DEX opportunity detected from fork state, revm-validated, executed on the fork;
  the same event flows Kafka → TimescaleDB reorg-safely; hot-path latency measured with documented
  method; differential pool-math tests ≥ 10k cases; zero hot-path allocations after warmup.
- **Result:** docs/specs/searcher.md. A real gap of $220 left by mainnet block 26,564,083 was found, confirmed in revm and taken
  on recorded state. Not done: liquidations in the searcher, private relays, a Sepolia run.

## Phase 8: C++ backtester, quant analytics, paper engine `[x]`
- **Gate:** determinism (identical hash ≥ 10 runs); no-look-ahead tests; Python cross-check within
  tolerance; ASan/UBSan/TSan clean; replay throughput measured; paper engine halts on risk limit.
- **Result:** docs/specs/backtester.md, docs/research/cex-dex-arbitrage.md. C++, Rust and Python give identical fills on real data. The
  strategy makes no trade out of sample. Not done: resting orders, reconnecting paper sessions, a second strategy.

## Phase 9: ML pipeline + serving `[ ]`
- **Gate:** each model vs baselines on held-out future windows; leakage tests; calibration; serving
  latency measured; fallback-to-baseline tested; drift alert fires in a test. Ship the baseline if it wins.

## Phase 10: Console + guided demo `[ ]`
- **Gate:** full 10-step demo from the UI with real data; Lighthouse / Web Vitals / bundle budgets
  enforced in CI; axe 0 violations; Playwright E2E for every key flow.

## Phase 11: Hardening `[ ]`
- **Gate:** mutation testing, static analysis clean, prover completion, k6 load, chaos suite
  (Kafka/Redis/Timescale/RPC loss, reorgs, attester down, relayer/searcher crash) with recovery time
  and data loss documented; runbooks; CI green.

## Phase 12: Release `[ ]`
Sepolia / Solana devnet / Sui testnet deployments (verified), services deployed, web on Vercel,
README "By the numbers" from benchmark-machine data, demo script, FINAL_REVIEW.md.

## Automated E2E scenarios (must exist by the phase noted)
| Scenario | Phase |
|---|---|
| EVM→Solana intent filled and settled | 4 |
| EVM→Sui intent filled and settled | 4 |
| Timeout refund | 4 |
| Duplicate fill rejected | 4 |
| Replayed attestation rejected | 4 |
| Unbonded solver rejected | 4 |
| Bad solver slashed | 4 |
| Attester minority compromise cannot settle | 4 |
| Arbitrage detected, simulated, executed on fork ≥ threshold | 7 |
| Liquidation executed on fork | 5 |
| Pipeline reorg: no duplicate/missing rows | 6 |
| Kafka consumer crash and resume, no loss | 6 |
| Backtest reproducible hash | 8 |
| Paper engine hits risk limit and halts | 8 |
| ML service falls back to baseline when stale | 9 |
