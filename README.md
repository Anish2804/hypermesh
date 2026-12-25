# HyperMesh

**Intent-based multi-chain settlement across Ethereum, Solana and Sui, plus a low-latency Rust/C++
MEV and quant engine and a real-time multi-chain data and ML pipeline.**

[![evm](https://github.com/Anish2804/hypermesh/actions/workflows/evm-ci.yml/badge.svg)](https://github.com/Anish2804/hypermesh/actions/workflows/evm-ci.yml)
[![rust](https://github.com/Anish2804/hypermesh/actions/workflows/rust-ci.yml/badge.svg)](https://github.com/Anish2804/hypermesh/actions/workflows/rust-ci.yml)
[![solana](https://github.com/Anish2804/hypermesh/actions/workflows/solana-ci.yml/badge.svg)](https://github.com/Anish2804/hypermesh/actions/workflows/solana-ci.yml)
[![sui](https://github.com/Anish2804/hypermesh/actions/workflows/sui-ci.yml/badge.svg)](https://github.com/Anish2804/hypermesh/actions/workflows/sui-ci.yml)
[![cpp](https://github.com/Anish2804/hypermesh/actions/workflows/cpp-ci.yml/badge.svg)](https://github.com/Anish2804/hypermesh/actions/workflows/cpp-ci.yml)
[![python](https://github.com/Anish2804/hypermesh/actions/workflows/python-ci.yml/badge.svg)](https://github.com/Anish2804/hypermesh/actions/workflows/python-ci.yml)
[![web](https://github.com/Anish2804/hypermesh/actions/workflows/web-ci.yml/badge.svg)](https://github.com/Anish2804/hypermesh/actions/workflows/web-ci.yml)
[![security](https://github.com/Anish2804/hypermesh/actions/workflows/security.yml/badge.svg)](https://github.com/Anish2804/hypermesh/actions/workflows/security.yml)

> **Status: Phase 8 of 12 complete.** An intent opened on an EVM chain is filled on Solana or Sui, attested
> by a 2-of-3 committee and settled, refunded or slashed, with crashing services and a lying attester in the loop.
> The settlement path is deployed on **testnets only** (Sepolia, Solana devnet, Sui testnet; addresses in
> [deployments/testnet.json](deployments/testnet.json)), with test tokens and a single operator running all services.
> Flash arbitrage and liquidation contracts are tested on recorded mainnet state and deployed nowhere.
> A reorg-safe pipeline indexes all three chains into TimescaleDB and Redis and is audited against the chain in CI.
> A searcher finds real price gaps in recorded mainnet state, confirms them in revm and takes them on a **local fork only**.
> A deterministic C++ backtester and a paper-trading engine test a CEX/DEX arbitrage on real data. It finds
> [nothing worth trading](docs/research/cex-dex-arbitrage.md), and the report says why.
> The ML models and full console are *planned*, not built yet. See [docs/PLAN.md](docs/PLAN.md) and [how fills are verified](docs/specs/fills.md).

## What it will do
1. A user signs a cross-chain swap **intent** (EIP-712) on an EVM chain; funds are escrowed.
2. A **bonded solver** fills it on Solana or Sui.
3. An **M-of-N attester committee** verifies the fill at finality and signs; the origin chain releases
   escrow to the solver. Past the deadline the user gets a refund; invalid fills are rejected and slashed.
4. A **searcher** detects atomic arbitrage / non-victim backrun / liquidation opportunities from live
   state, validates them with revm simulation and executes **only on a local mainnet fork or testnets**.
5. A **reorg-safe pipeline** streams multi-chain events through Kafka into TimescaleDB and Redis.
6. A deterministic **C++20 backtester**, a paper-trading engine and **ML models** (slippage, gas spikes,
   liquidation-cascade risk) evaluated honestly against baselines.
7. The **HyperMesh Terminal** console shows all of it live.

## By the numbers
<!-- numbers:start -->
| Metric | Result | Conditions | Evidence |
|---|---|---|---|
| Line+branch coverage, core contracts | 99.35% lines, 100% branches (src excl. mocks) | CI, 2026-12-13 | [evm-ci run 49089378784](https://github.com/Anish2804/hypermesh/actions/runs/49089378784) (coverage job) |
| Fuzz runs per test (CI) | 10,000 × 9 properties, 0 failures | CI, 2026-12-13 | [evm-ci run 49089378784](https://github.com/Anish2804/hypermesh/actions/runs/49089378784) (forge job, `ci` profile) |
| Invariant runs × depth, violations | 1,000 × 64 (64,000 calls), 6 invariants, 0 violations | CI, 2026-12-13 | [evm-ci run 49089378784](https://github.com/Anish2804/hypermesh/actions/runs/49089378784) |
| Slither + Aderyn open high/medium | 0 (Slither 0.11.6 after triage, docs/security/slither-triage.md; Aderyn retired upstream, ADR-0018) | CI, 2026-12-13 | [evm-ci run 49089378784](https://github.com/Anish2804/hypermesh/actions/runs/49089378784) (slither job) |
| Gas per operation table + CI regression check | 9 operations in contracts/evm/snapshots/IntentEscrow.json; CI fails on drift | CI, 2026-12-13 | [evm-ci run 49089378784](https://github.com/Anish2804/hypermesh/actions/runs/49089378784) |
| Instruction coverage with negative tests | 25/25 instructions (16 escrow + 9 registry) exercised, each with ≥ 1 negative test asserting the exact error code; 60 LiteSVM tests | CI, 2026-12-13 | [solana-ci run 49119162011](https://github.com/Anish2804/hypermesh/actions/runs/49119162011); checklist docs/security/solana-account-validation.md |
| CU per instruction, Anchor vs Pinocchio | open: Pinocchio 11,761 vs Anchor 23,867 CU (50.7% saved); 9-instruction table in BENCHMARKS.md | CI, 2026-12-13 | [solana-ci run 49119162011](https://github.com/Anish2804/hypermesh/actions/runs/49119162011) |
| Fuzz campaign (Trident or equivalent) | 1,000 cases × ≤ 48 actions, model-based (ADR-0020), INV-1..6 checked every step, 0 failures | CI, 2026-12-13 | [solana-ci run 49119453316](https://github.com/Anish2804/hypermesh/actions/runs/49119453316) |
| Move test coverage | 100% on all 5 modules (172 tests); 2 model-based fuzz suites × 1,000 seeds, 0 failures | CI, 2026-12-24 | [sui-ci run 51620339493](https://github.com/Anish2804/hypermesh/actions/runs/51620339493) |
| Prover specs verified / total | 10 / 10 written specs verified (5 arithmetic and rule, 3 bond, 2 exit); unspecified functions are listed in docs/specs/sui-contracts.md | CI, 2026-12-24 | [sui-ci run 51620339493](https://github.com/Anish2804/hypermesh/actions/runs/51620339493) |
| Success rate over ≥ 200 scripted intents with faults | 400 / 400 intents ended as planned: 280 settled, 120 refunded by design (200 per destination, local chains) with 105 service kills, dropped attestation requests and 1 of 3 attesters lying | CI, 2026-12-24 | [e2e run 51628566513](https://github.com/Anish2804/hypermesh/actions/runs/51628566513) |
| Invalid-fill rejection over ≥ 100 adversarial cases | 550 / 550 rejected (540 on the origin by `eth_call`, each with the expected error; 10 second fills on the destinations; local chains) | CI, 2026-12-24 | [e2e run 51628566513](https://github.com/Anish2804/hypermesh/actions/runs/51628566513) |
| Refund correctness | 120 / 120 refunds correct, 96 of them with the solver bond paid to the user (local chains) | CI, 2026-12-24 | [e2e run 51628566513](https://github.com/Anish2804/hypermesh/actions/runs/51628566513) |
| Lost / double-settled intents in failure drills | 0 lost, 0 double-settled over 400 intents; every payout and origin balance checked (local chains) | CI, 2026-12-24 | [e2e run 51628566513](https://github.com/Anish2804/hypermesh/actions/runs/51628566513) |
| Arbitrage and liquidation on mainnet state, profit or revert | 5 / 5 tests on recorded state of block 26,564,000 (SIMULATED): 2 liquidations of a real position, 2 arbitrages after an induced price gap, 1 healthy position rejected | CI, 2026-12-24 | [evm-ci run 51644090129](https://github.com/Anish2804/hypermesh/actions/runs/51644090129) (fork job) |
| Hot-path heap allocations after warmup | 0 allocations from raw log to decision over 962 pool updates (100 real mainnet blocks) | CI, 2026-12-25 | [rust-ci run 51813163608](https://github.com/Anish2804/hypermesh/actions/runs/51813163608), `hm-strategies` test `allocations` |
| Differential pool-math cases matching on-chain (v2/v3) | ≥ 10,000 v2 quotes and ≥ 10,800 v3 swaps (4 fee tiers) compared with mainnet pool bytecode in revm, 0 differences; the tests enforce these minimums | CI, 2026-12-25 | [rust-ci run 51813163608](https://github.com/Anish2804/hypermesh/actions/runs/51813163608), `hm-evm-sim` test `differential` |
| Detector precision/recall vs brute-force oracle | 0 invented, 0 missed; 747 opportunities in 962 states of 5 pools (recorded mainnet blocks, before gas, most states mid-block) | CI, 2026-12-25 | [rust-ci run 51813163608](https://github.com/Anish2804/hypermesh/actions/runs/51813163608), `hm-strategies` test `replay` |
| Determinism: identical hash across runs | 10 runs on 1 to 4 threads give identical reports, equal to the one in the repository (8,569,272 real events, 60 settings) | CI, 2026-12-25 | [cpp-ci run 51822397170](https://github.com/Anish2804/hypermesh/actions/runs/51822397170), job `backtest` |
| C++ vs Python reference match | every fill identical (22,252 fills: 3 real days × 4 settings), 13 statistics within 1e-9; Rust paper engine identical on all 21 days | CI, 2026-12-25 | [cpp-ci run 51822397170](https://github.com/Anish2804/hypermesh/actions/runs/51822397170), job `backtest` |
| Sanitizers (ASan/UBSan/TSan) | clean: ASan + UBSan and TSan, each with GCC and Clang, 26 tests | CI, 2026-12-25 | [cpp-ci run 51822397170](https://github.com/Anish2804/hypermesh/actions/runs/51822397170), jobs `build-test` |
| Core line coverage | 96% of lines (406 of 421), backtester headers | CI, 2026-12-25 | [cpp-ci run 51822397170](https://github.com/Anish2804/hypermesh/actions/runs/51822397170), job `coverage` |
| Reorg replay duplicates / gaps | 0 / 0 after 120 reorgs of depth 1 to 40 (local chain, 1504 events and 1075 intents compared with the node in both stores) | CI, 2026-12-25 | [e2e run 51794132546](https://github.com/Anish2804/hypermesh/actions/runs/51794132546) (pipeline job) |
| Consumer crash/resume loss | 0 lost over 88 `SIGKILL`s of indexer and sinks, same run | CI, 2026-12-25 | [e2e run 51794132546](https://github.com/Anish2804/hypermesh/actions/runs/51794132546) (pipeline job) |
| `make up` cold start, fresh clone (lite) | 41 s (images pulled, clean runner) | CI, 2026-12-13 | [e2e run 49086595462](https://github.com/Anish2804/hypermesh/actions/runs/49086595462) |
| gitleaks findings | 0 (full history) | CI, 2026-12-13 | [security run](https://github.com/Anish2804/hypermesh/pull/1/checks) |
| Trivy critical findings | 0 (fs scan: vuln, secret, misconfig) | CI, 2026-12-13 | [security run](https://github.com/Anish2804/hypermesh/pull/1/checks) |
| CI total wall time (fast path) | 88 s (9 workflows in parallel; longest = e2e) | CI, 2026-12-13 | [PR #1 checks](https://github.com/Anish2804/hypermesh/pull/1/checks) |
<!-- numbers:end -->

## Quickstart (Phase 0)
Requirements: Linux or WSL2, Docker Engine, git, curl, [uv](https://docs.astral.sh/uv/), Rust (rustup).
```bash
git clone https://github.com/Anish2804/hypermesh && cd hypermesh
./scripts/install-toolchains.sh   # Foundry, Sui, CMake, Ninja, clang-tidy (user space)
cp .env.example .env              # optional: set ETH_RPC_URL to fork mainnet (read-only)
make up                           # TimescaleDB + Redis + Anvil, waits for health, runs smoke checks
make down
```

## Repository layout
| Path | Contents |
|---|---|
| `contracts/evm` | Foundry: intents, solvers, settlement, AMM hooks, flash arb, liquidation |
| `contracts/solana` | Anchor workspace + Pinocchio hot path |
| `contracts/sui` | Move package: escrow, registry, orderbook + prover specs |
| `crates/` | Rust workspace: types, ingest, normalizer, simulators, strategies, executor, risk, paper, relayer, solver, attester |
| `cpp/backtester` | C++20 walk-forward backtester |
| `pipeline/` | indexer, Kafka schemas, sinks, TimescaleDB migrations |
| `ml/` | features, models, training, FastAPI serving |
| `services/api` | Axum backend for the console |
| `apps/web` | Next.js console (HyperMesh Terminal) |
| `docs/` | plan, ADRs, scorecard, benchmarks, design system, security |

## Ethics and safety
- Mainnet is **read-only**. No real funds are traded.
- Strategies are limited to atomic arbitrage, backruns of non-victim state changes and liquidations.
  **No sandwiching or front-running of users anywhere in the code** ([ADR-0002](docs/DECISIONS.md)).
- Settlement is **committee-attested, not trustless** ([ADR-0005](docs/DECISIONS.md)).
- Nothing here is audited. Backtest and paper results are not a promise of returns.

## License
MIT
