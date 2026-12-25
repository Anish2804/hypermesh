# HyperMesh scorecard

**Real measurements only.** Targets come from the brief (§10.5); a target is not a result.
- `Source`: `CI` (GitHub Actions run), `bench` (benchmark machine, docs/BENCHMARK_PLAN.md), `dev laptop`.
- `dev laptop` numbers are never published in the README or resume bullets (`make scorecard` skips them).
  Latency/throughput/load numbers are publishable only from `bench`.
- `Status`: `not yet measured` · `measured` · `missed (see BENCHMARKS.md)` · `n/a yet`.
- Every measured row links its evidence (CI run, report file, or BENCHMARKS.md section).

Last updated: 2026-12-25 (Phase 8).

<!-- scorecard:table:start -->
| ID | Area | Metric | Target | Measured | Source | Date | Evidence | Status |
|---|---|---|---|---|---|---|---|---|
| EVM-1 | EVM | Line+branch coverage, core contracts | ≥ 95% | 99.35% lines, 100% branches (src excl. mocks) | CI | 2026-12-13 | [evm-ci run 49089378784](https://github.com/Anish2804/hypermesh/actions/runs/49089378784) (coverage job) | measured |
| EVM-2 | EVM | Line+branch coverage, overall | ≥ 90% | 98.79% lines, 93.24% branches (all src incl. test mocks) | dev laptop | 2026-12-13 | forge coverage --ir-minimum, excluding test and script dirs | measured |
| EVM-3 | EVM | Fuzz runs per test (CI) | ≥ 10,000 | 10,000 × 9 properties, 0 failures | CI | 2026-12-13 | [evm-ci run 49089378784](https://github.com/Anish2804/hypermesh/actions/runs/49089378784) (forge job, `ci` profile) | measured |
| EVM-4 | EVM | Invariant runs × depth, violations | ≥ 1,000 × ≥ 50, 0 | 1,000 × 64 (64,000 calls), 6 invariants, 0 violations | CI | 2026-12-13 | [evm-ci run 49089378784](https://github.com/Anish2804/hypermesh/actions/runs/49089378784) | measured |
| EVM-5 | EVM | Mutation score (intent/settlement) | published | – | – | – | – | not yet measured |
| EVM-6 | EVM | Slither + Aderyn open high/medium | 0 | 0 (Slither 0.11.6 after triage, docs/security/slither-triage.md; Aderyn retired upstream, ADR-0018) | CI | 2026-12-13 | [evm-ci run 49089378784](https://github.com/Anish2804/hypermesh/actions/runs/49089378784) (slither job) | measured |
| EVM-7 | EVM | Gas per operation table + CI regression check | present | 9 operations in contracts/evm/snapshots/IntentEscrow.json; CI fails on drift | CI | 2026-12-13 | [evm-ci run 49089378784](https://github.com/Anish2804/hypermesh/actions/runs/49089378784) | measured |
| SOL-1 | Solana | Instruction coverage with negative tests | 100% | 25/25 instructions (16 escrow + 9 registry) exercised, each with ≥ 1 negative test asserting the exact error code; 60 LiteSVM tests | CI | 2026-12-13 | [solana-ci run 49119162011](https://github.com/Anish2804/hypermesh/actions/runs/49119162011); checklist docs/security/solana-account-validation.md | measured |
| SOL-2 | Solana | CU per instruction, Anchor vs Pinocchio | table + % saved | open: Pinocchio 11,761 vs Anchor 23,867 CU (50.7% saved); 9-instruction table in BENCHMARKS.md | CI | 2026-12-13 | [solana-ci run 49119162011](https://github.com/Anish2804/hypermesh/actions/runs/49119162011) | measured |
| SOL-3 | Solana | Fuzz campaign (Trident or equivalent) | results published | 1,000 cases × ≤ 48 actions, model-based (ADR-0020), INV-1..6 checked every step, 0 failures | CI | 2026-12-13 | [solana-ci run 49119453316](https://github.com/Anish2804/hypermesh/actions/runs/49119453316) | measured |
| SUI-1 | Sui | Move test coverage | report | 100% on all 5 modules (172 tests); 2 model-based fuzz suites × 1,000 seeds, 0 failures | CI | 2026-12-24 | [sui-ci run 51620339493](https://github.com/Anish2804/hypermesh/actions/runs/51620339493) | measured |
| SUI-2 | Sui | Prover specs verified / total | honest list | 10 / 10 written specs verified (5 arithmetic and rule, 3 bond, 2 exit); unspecified functions are listed in docs/specs/sui-contracts.md | CI | 2026-12-24 | [sui-ci run 51620339493](https://github.com/Anish2804/hypermesh/actions/runs/51620339493) | measured |
| XC-1 | Cross-chain | Intent→settlement latency p50/p95, EVM→Solana (testnet) | measured | p50 72 s, p95 120 s (10 of 10 intents settled, one at a time, 2 origin confirmations, so p95 is the slowest) | dev laptop | 2026-12-24 | [report](../deployments/testnet-latency-2026-12-24.json), ADR-0025 | measured |
| XC-2 | Cross-chain | Intent→settlement latency p50/p95, EVM→Sui (testnet) | measured | p50 84 s, p95 132 s (10 of 10 intents settled, one at a time, 2 origin confirmations, so p95 is the slowest) | dev laptop | 2026-12-24 | [report](../deployments/testnet-latency-2026-12-24.json), ADR-0025 | measured |
| XC-3 | Cross-chain | Success rate over ≥ 200 scripted intents with faults | measured | 400 / 400 intents ended as planned: 280 settled, 120 refunded by design (200 per destination, local chains) with 105 service kills, dropped attestation requests and 1 of 3 attesters lying | CI | 2026-12-24 | [e2e run 51628566513](https://github.com/Anish2804/hypermesh/actions/runs/51628566513) | measured |
| XC-4 | Cross-chain | Invalid-fill rejection over ≥ 100 adversarial cases | 100% | 550 / 550 rejected (540 on the origin by `eth_call`, each with the expected error; 10 second fills on the destinations; local chains) | CI | 2026-12-24 | [e2e run 51628566513](https://github.com/Anish2804/hypermesh/actions/runs/51628566513) | measured |
| XC-5 | Cross-chain | Refund correctness | 100% | 120 / 120 refunds correct, 96 of them with the solver bond paid to the user (local chains) | CI | 2026-12-24 | [e2e run 51628566513](https://github.com/Anish2804/hypermesh/actions/runs/51628566513) | measured |
| XC-6 | Cross-chain | Lost / double-settled intents in failure drills | 0 | 0 lost, 0 double-settled over 400 intents; every payout and origin balance checked (local chains) | CI | 2026-12-24 | [e2e run 51628566513](https://github.com/Anish2804/hypermesh/actions/runs/51628566513) | measured |
| DEFI-1 | DeFi | Arbitrage and liquidation on mainnet state, profit or revert | executes, reverts without profit | 5 / 5 tests on recorded state of block 26,564,000 (SIMULATED): 2 liquidations of a real position, 2 arbitrages after an induced price gap, 1 healthy position rejected | CI | 2026-12-24 | [evm-ci run 51644090129](https://github.com/Anish2804/hypermesh/actions/runs/51644090129) (fork job) | measured |
| LL-1 | Engine | Normalizer throughput per core (compact msgs) | ≥ 500k msg/s | 1.33M msg/s, one core (5 runs: 1.11M to 1.61M; raw JSON logs of real blocks) | dev laptop | 2026-12-25 | BENCHMARKS.md, Phase 7 | measured |
| LL-2 | Engine | Tick-to-normalized latency p50/p99/p99.9 | measured | p50 0.86 µs, p99 2.4 µs, p99.9 8.3 µs (median of 5 runs, 37,518 samples each, in memory) | dev laptop | 2026-12-25 | BENCHMARKS.md, Phase 7 | measured |
| LL-3 | Engine | Tick-to-decision p99 (single-pool arb check) | < 1 ms | p99 0.43 ms, p50 42 µs (median of 5 runs, worst p99 0.52 ms; 5 pools, all pairs with the changed pool) | dev laptop | 2026-12-25 | BENCHMARKS.md, Phase 7 | measured |
| LL-4 | Engine | Opportunity→simulated bundle p50/p95; sims/s/core | measured | block header → simulated p50 10.1 ms, p95 14.5 ms, of which decision 0.7 / 1.1 ms (local node; sims/s not measured) | dev laptop | 2026-12-25 | BENCHMARKS.md, Phase 7 | measured |
| LL-5 | Engine | Hot-path heap allocations after warmup | 0 | 0 allocations from raw log to decision over 962 pool updates (100 real mainnet blocks) | CI | 2026-12-25 | [rust-ci run 51813163608](https://github.com/Anish2804/hypermesh/actions/runs/51813163608), `hm-strategies` test `allocations` | measured |
| LL-6 | Engine | Ring-buffer stress message loss | 0 or counted policy | – | – | – | no ring buffer in the design, ADR-0027 | n/a yet |
| LL-7 | Engine | Differential pool-math cases matching on-chain (v2/v3) | ≥ 10,000, exact | ≥ 10,000 v2 quotes and ≥ 10,800 v3 swaps (4 fee tiers) compared with mainnet pool bytecode in revm, 0 differences; the tests enforce these minimums | CI | 2026-12-25 | [rust-ci run 51813163608](https://github.com/Anish2804/hypermesh/actions/runs/51813163608), `hm-evm-sim` test `differential` | measured |
| LL-8 | Engine | Detector precision/recall vs brute-force oracle | measured | 0 invented, 0 missed; 747 opportunities in 962 states of 5 pools (recorded mainnet blocks, before gas, most states mid-block) | CI | 2026-12-25 | [rust-ci run 51813163608](https://github.com/Anish2804/hypermesh/actions/runs/51813163608), `hm-strategies` test `replay` | measured |
| BT-1 | Backtester | Replay throughput, single thread | ≥ 1M events/s | 262M events/s on 21 days of trades and swaps (most only change a price); 19M events/s on live data with order book changes | dev laptop | 2026-12-25 | BENCHMARKS.md, Phase 8 | measured |
| BT-2 | Backtester | Determinism: identical hash across runs | ≥ 10 runs | 10 runs on 1 to 4 threads give identical reports, equal to the one in the repository (8,569,272 real events, 60 settings) | CI | 2026-12-25 | [cpp-ci run 51822397170](https://github.com/Anish2804/hypermesh/actions/runs/51822397170), job `backtest` | measured |
| BT-3 | Backtester | C++ vs Python reference match | within tolerance | every fill identical (22,252 fills: 3 real days × 4 settings), 13 statistics within 1e-9; Rust paper engine identical on all 21 days | CI | 2026-12-25 | [cpp-ci run 51822397170](https://github.com/Anish2804/hypermesh/actions/runs/51822397170), job `backtest` | measured |
| BT-4 | Backtester | Sanitizers (ASan/UBSan/TSan) | clean | clean: ASan + UBSan and TSan, each with GCC and Clang, 26 tests | CI | 2026-12-25 | [cpp-ci run 51822397170](https://github.com/Anish2804/hypermesh/actions/runs/51822397170), jobs `build-test` | measured |
| BT-5 | Backtester | Core line coverage | ≥ 85% | 96% of lines (406 of 421), backtester headers | CI | 2026-12-25 | [cpp-ci run 51822397170](https://github.com/Anish2804/hypermesh/actions/runs/51822397170), job `coverage` | measured |
| DP-1 | Pipeline | Sustained ingest throughput | ≥ 50k events/s | 37k events/s Kafka → TimescaleDB, one stream, 1M SEED events | dev laptop | 2026-12-25 | BENCHMARKS.md, Phase 6 | missed (see BENCHMARKS.md) |
| DP-2 | Pipeline | Chain event → TimescaleDB p95 | < 500 ms | p50 24 ms, p95 41 ms, max 157 ms (300 blocks, block mined → SQL commit, 20 ms polling, local chain) | dev laptop | 2026-12-25 | BENCHMARKS.md, Phase 6 | measured |
| DP-3 | Pipeline | Chain event → Redis p95 | < 100 ms | p50 20 ms, p95 33 ms, max 150 ms (same 300 blocks, block mined → Redis write) | dev laptop | 2026-12-25 | BENCHMARKS.md, Phase 6 | measured |
| DP-4 | Pipeline | Reorg replay duplicates / gaps | 0 / 0 | 0 / 0 after 120 reorgs of depth 1 to 40 (local chain, 1504 events and 1075 intents compared with the node in both stores) | CI | 2026-12-25 | [e2e run 51794132546](https://github.com/Anish2804/hypermesh/actions/runs/51794132546) (pipeline job) | measured |
| DP-5 | Pipeline | Consumer crash/resume loss | 0 | 0 lost over 88 `SIGKILL`s of indexer and sinks, same run | CI | 2026-12-25 | [e2e run 51794132546](https://github.com/Anish2804/hypermesh/actions/runs/51794132546) (pipeline job) | measured |
| DP-6 | Pipeline | Dashboard query p95 (continuous aggregates) | < 100 ms | p50 0.9 ms, p95 2.0 ms (200 runs, one week by hour, 1M SEED events) | dev laptop | 2026-12-25 | BENCHMARKS.md, Phase 6 | measured |
| DP-7 | Pipeline | Backfill speed (blocks or slots/s) | measured | 490 blocks/s on Sepolia (4,853 blocks in 9.9 s through a free public RPC) | dev laptop | 2026-12-25 | BENCHMARKS.md, Phase 6 | measured |
| ML-1 | ML | Slippage model vs baseline (held-out window) | reported honestly | – | – | – | – | not yet measured |
| ML-2 | ML | Gas-spike classifier vs baseline (AUC/Brier/calibration) | reported honestly | – | – | – | – | not yet measured |
| ML-3 | ML | Liquidation-cascade indicator vs baseline | reported honestly | – | – | – | – | not yet measured |
| ML-4 | ML | Inference p95, single sample, CPU | < 20 ms | – | – | – | – | not yet measured |
| QA-1 | Quality | Rust coverage, non-hot-path crates | ≥ 80% | – | – | – | – | not yet measured |
| QA-2 | Quality | Python coverage (ML/serving) | ≥ 85% | – | – | – | – | not yet measured |
| QA-3 | Quality | Frontend coverage | ≥ 80% | – | – | – | – | not yet measured |
| API-1 | API | p95 uncached / cached under k6 | < 300 ms / < 100 ms | – | – | – | – | not yet measured |
| API-2 | API | Error rate under k6 | < 0.1% | – | – | – | – | not yet measured |
| FE-1 | Frontend | Lighthouse mobile Perf / A11y / BP / SEO | ≥ 95 / 100 / ≥ 95 / ≥ 90 | – | – | – | – | not yet measured |
| FE-2 | Frontend | LCP / INP / CLS | < 1.8 s / < 150 ms / < 0.02 | – | – | – | – | not yet measured |
| FE-3 | Frontend | Initial route JS (gz) | ≤ 150 KB | – | – | – | – | not yet measured |
| FE-4 | Frontend | axe violations on key pages | 0 | – | – | – | – | not yet measured |
| OPS-1 | Ops | `make up` cold start, fresh clone (lite) | < 10 min | 41 s (images pulled, clean runner) | CI | 2026-12-13 | [e2e run 49086595462](https://github.com/Anish2804/hypermesh/actions/runs/49086595462) | measured |
| OPS-2 | Ops | gitleaks findings | 0 | 0 (full history) | CI | 2026-12-13 | [security run](https://github.com/Anish2804/hypermesh/pull/1/checks) | measured |
| OPS-3 | Ops | Trivy critical findings | 0 | 0 (fs scan: vuln, secret, misconfig) | CI | 2026-12-13 | [security run](https://github.com/Anish2804/hypermesh/pull/1/checks) | measured |
| OPS-4 | Ops | Chaos suite data loss / recovery time | 0 / documented | – | – | – | – | not yet measured |
| OPS-5 | Ops | CI total wall time (fast path) | documented | 88 s (9 workflows in parallel; longest = e2e) | CI | 2026-12-13 | [PR #1 checks](https://github.com/Anish2804/hypermesh/pull/1/checks) | measured |
<!-- scorecard:table:end -->

## Phase diffs
Each phase appends the before/after diff of the table above.

### Phase 0 (2026-12-13)
```diff
- | OPS-1 | `make up` cold start, fresh clone (lite) | – | not yet measured |
+ | OPS-1 | `make up` cold start, fresh clone (lite) | 41 s (clean GitHub runner, images pulled) | CI | measured |
- | OPS-2 | gitleaks findings | – | not yet measured |
+ | OPS-2 | gitleaks findings | 0 (full history) | CI | measured |
- | OPS-3 | Trivy critical findings | – | not yet measured |
+ | OPS-3 | Trivy critical findings | 0 | CI | measured |
- | OPS-5 | CI total wall time (fast path) | – | not yet measured |
+ | OPS-5 | CI total wall time (fast path) | 88 s | CI | measured |
```
All other rows: unchanged ("not yet measured"). Dev-laptop reference for OPS-1 (unpublished): 167 s
including first image pulls, 6 s from a fresh clone with images cached (docs/BENCHMARKS.md).
Phase 0 also produced non-scorecard evidence: token contrast gate 132/132 checks pass (WCAG 2.2 AA),
gitleaks 0 findings locally, every scaffold builds/tests locally (see the Phase 0 report).

### Phase 3 (2026-12-24)
```diff
- | SUI-1 | Move test coverage | – | not yet measured |
+ | SUI-1 | Move test coverage | 100% on all 5 modules, 172 tests, 2 fuzz suites × 1,000 seeds | CI | measured |
- | SUI-2 | Prover specs verified / total | – | not yet measured |
+ | SUI-2 | Prover specs verified / total | 10 / 10 written specs; coverage of functions is partial | CI | measured |
```

### Phase 4 (2026-12-24)
```diff
- | XC-3 | Success rate over ≥ 200 scripted intents with faults | – | not yet measured |
+ | XC-3 | Success rate over ≥ 200 scripted intents with faults | 400 / 400 intents ended as planned | CI | measured |
- | XC-4 | Invalid-fill rejection over ≥ 100 adversarial cases | – | not yet measured |
+ | XC-4 | Invalid-fill rejection over ≥ 100 adversarial cases | 550 / 550 rejected | CI | measured |
- | XC-5 | Refund correctness | – | not yet measured |
+ | XC-5 | Refund correctness | 120 / 120 refunds correct, 96 of them with the solver bond paid to the user | CI | measured |
- | XC-6 | Lost / double-settled intents in failure drills | – | not yet measured |
+ | XC-6 | Lost / double-settled intents in failure drills | 0 lost, 0 double-settled over 400 intents; every payout and origin balance checked | CI | measured |
```
XC-1 and XC-2 ask for testnet latency and were measured after Phase 5 (below). For reference only, open to
settled on local chains in the same CI run, with faults injected: p50 / p95 of 11 / 14 s (Solana) and 32 / 59 s (Sui).
Sui is slower here because the reference solver sends one Sui transaction at a time.

### Phase 5 (2026-12-24)
```diff
+ | DEFI-1 | Arbitrage and liquidation on mainnet state, profit or revert | 5 / 5 tests on recorded state of block 26,564,000 (SIMULATED) | CI | measured |
```
New row: the brief defines no metric for this phase. Profits are not listed, because they are simulated, before gas, and the
price gap of the arbitrages is induced by the test (ADR-0015).

Measured in the same step, on Sepolia, Solana devnet and Sui testnet (`dev laptop`, not published):
```diff
- | XC-1 | Intent→settlement latency p50/p95, EVM→Solana (testnet) | – | not yet measured |
+ | XC-1 | Intent→settlement latency p50/p95, EVM→Solana (testnet) | 72 s / 120 s, n = 10 | dev laptop | measured |
- | XC-2 | Intent→settlement latency p50/p95, EVM→Sui (testnet) | – | not yet measured |
+ | XC-2 | Intent→settlement latency p50/p95, EVM→Sui (testnet) | 84 s / 132 s, n = 10 | dev laptop | measured |
```
Times are Sepolia block timestamps, so they are multiples of its 12 s block time.

### Phase 6 (2026-12-25)
```diff
- | DP-1..DP-7 | Pipeline | – | not yet measured |
+ | DP-1 | Sustained ingest throughput | 37k events/s, target 50k | dev laptop | missed |
+ | DP-2 | Chain event → TimescaleDB p95 | 41 ms | dev laptop | measured |
+ | DP-3 | Chain event → Redis p95 | 33 ms | dev laptop | measured |
+ | DP-4 | Reorg replay duplicates / gaps | 0 / 0 | CI | measured |
+ | DP-5 | Consumer crash/resume loss | 0 | CI | measured |
+ | DP-6 | Dashboard query p95 | 2.0 ms | dev laptop | measured |
+ | DP-7 | Backfill speed | 490 blocks/s (Sepolia) | dev laptop | measured |
```
Only DP-4 and DP-5 are published; the others are latency and load numbers from the laptop.

### Phase 7 (2026-12-25)
```diff
- | LL-1..LL-8 | Engine | – | not yet measured |
+ | LL-1 | Normalizer throughput per core | 1.33M msg/s | dev laptop | measured |
+ | LL-2 | Tick-to-normalized p50 / p99 / p99.9 | 0.86 / 2.4 / 8.3 µs | dev laptop | measured |
+ | LL-3 | Tick-to-decision p99 | 0.43 ms, target < 1 ms | dev laptop | measured |
+ | LL-4 | Block header → simulated p50 / p95 | 10.1 / 14.5 ms | dev laptop | measured |
+ | LL-5 | Hot-path heap allocations | 0 | CI | measured |
+ | LL-6 | Ring-buffer message loss | no ring buffer | – | n/a yet |
+ | LL-7 | Differential pool math | ≥ 10,000 v2 and ≥ 10,800 v3, exact | CI | measured |
+ | LL-8 | Detector vs brute force | 0 invented, 0 missed | CI | measured |
```
Only LL-5, LL-7 and LL-8 are published. Profits are not listed: they are simulated and before gas.

### Phase 8 (2026-12-25)
```diff
- | BT-1..BT-5 | Backtester | – | not yet measured |
+ | BT-1 | Replay throughput, single thread | 262M events/s trades, 19M with order book | dev laptop | measured |
+ | BT-2 | Determinism | 10 identical runs | CI | measured |
+ | BT-3 | C++ vs Python | fills identical, statistics within 1e-9 | CI | measured |
+ | BT-4 | Sanitizers | clean | CI | measured |
+ | BT-5 | Core line coverage | 96% | CI | measured |
```
BT-1 is not published. The strategy's result (no trade out of sample) is in docs/research/cex-dex-arbitrage.md.
