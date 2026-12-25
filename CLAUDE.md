# CLAUDE.md: HyperMesh working notes

Read this first in every session. Keep it current at the end of every phase.

## What this is
HyperMesh is an intent-based multi-chain settlement protocol (EVM / Solana / Sui) plus a
low-latency Rust/C++ MEV and quant engine and a real-time data + ML pipeline.
Full brief: docs/PLAN.md (phases + gates). Decisions: docs/DECISIONS.md. Metrics: docs/SCORECARD.md.

## Current status
- Phase 0 (Foundation): complete, tag `phase-0-complete`.
- Phase 1 (EVM intent core): complete, tag `phase-1-complete`.
- Phase 2 (Solana programs): complete, tag `phase-2-complete`.
- Phase 3 (Sui Move): complete, tag `phase-3-complete`.
  `intent_escrow`, `solver_registry`, `attestation`, `orderbook`, `tick_bitmap` in `contracts/sui`; prover specs in
  `contracts/sui/specs`; spec docs/specs/sui-contracts.md; checklist docs/security/sui-checklist.md.
- Phase 4 (cross-chain settlement, MVP cut 1): complete, tag `phase-4-complete`.
  Fill programs `intent_filler` (Solana, Sui); `hm-chains`, `hm-attester`, `hm-relayer`, `hm-solver`, `hm-cli`; harness
  `hm-e2e`; explorer `apps/web/src/app/intents`; spec docs/specs/fills.md; ADR-0023.
- Testnets: Sepolia (escrow, registry, verifier), Solana devnet (`intent_filler`), Sui testnet (package); public addresses in
  `deployments/testnet.json`, `scripts/testnet.sh balances|deploy|run`, throwaway keys in `~/.config/hypermesh/testnet`
  (never in the repo), ADR-0025. The DeFi contracts and the Solana/Sui escrows are not deployed.
- Phase 5 (DeFi modules): complete, tag `phase-5-complete`. `contracts/evm/src/defi` (FlashArbRouter, LiquidationVault,
  VolatilityFeeHook), fork tests in `test/fork`; ADR-0024; docs/security/volatility-fee-hook.md.
- Phase 6 (data pipeline): complete, tag `phase-6-complete`. `pipeline/{kafka,indexer,consumers,migrations,e2e}`
  (`hm-stream`, `hm-indexer`, `hm-sink`, `hm-pipeline-e2e`); spec docs/specs/pipeline.md; runbook docs/runbooks/pipeline.md; ADR-0026.
- Phase 7 (searcher): complete, tag `phase-7-complete`. `hm-{ingest,normalizer,evm-sim,svm-sim,strategies,risk,executor,searcher}`,
  recorded mainnet data in their `fixtures`; spec docs/specs/searcher.md; ADR-0027. No liquidations, relays or Sepolia run yet.
- Phase 8 (backtester, paper engine): complete, tag `phase-8-complete`. `cpp/backtester`, `crates/hm-paper`, `ml/reference`; real data in
  `benchmarks/market`; specs docs/specs/{backtester,event-log}.md; result docs/research/cex-dex-arbitrage.md; ADR-0028.
- Next: Phase 9 (ML pipeline and serving).

## Non-negotiable rules (summary; full text in docs/DECISIONS.md ADR-0001/0002)
1. Mainnet is READ-ONLY. Execution only on local fork (Anvil), Sepolia, Solana localnet/devnet, Sui localnet/testnet. No real funds.
2. Strategies: atomic arbitrage, backruns of non-victim state changes, liquidations. **No sandwiching or front-running of users, anywhere, even in simulation.**
3. No fake data: no hardcoded hashes, balances, prices, PnL, latencies. Demo data is real or labelled SEED/REPLAY.
4. Money = integer base units / fixed point. Floats only in clearly separated stats/ML code.
5. Never invent addresses, program IDs, ABIs or versions; verify from official sources, else record an assumption.
6. Only Anvil/throwaway keys in `.env.example`; real keys only in gitignored `.env`. Never print or commit secrets.
7. Laptop numbers are "dev laptop" only and never public. No benchmark machine will be rented (rule 9); see ADR-0021.
8. Don't start phase N+1 until phase N is green, committed, scored, and the reviewer says "go".
9. **Zero budget (ADR-0021):** nothing paid, no trials that can start billing. Free tiers, faucets, CI and the laptop only.

## Dev machine constraints (docs/ENVIRONMENT.md)
8 GB laptop, WSL2 (~4.8 GiB visible, 4 vCPU), shared with two other Claude sessions.
- Run `scripts/preflight.sh` before heavy work (Makefile does it). Stop if < 1.5 GB available.
- Never run two heavy things at once. `CARGO_BUILD_JOBS=2`.
- `/tmp` is a RAM-backed tmpfs (2.5 GB): never download or build large things there.
- Never touch containers/processes/volumes not started by this project. Sibling project
  `paycore` uses host ports 5433/6380/9092.

## Ports and names (unique to this project)
Compose project `hypermesh`, containers `hm-*`, volumes `hypermesh_hm_*`. All bound to 127.0.0.1.
| Service | Host port |
|---|---|
| TimescaleDB | 18432 |
| Redis | 18379 |
| Anvil | 18545 |
| Kafka (external) | 18092 |
| Solana RPC / WS / faucet | 18899 / 18900 / 18990 (gossip 18001, dynamic 18002-18030) |
| Sui RPC / faucet | 19000 / 19123 |
| Relayer API / attesters | 18100 / 18101+ |
| E2E Anvil (`scripts/e2e.sh`, `scripts/pipeline.sh`, `scripts/searcher.sh`) | 18546 |
| Schema registry (Karapace) | 18085 |
| Reserved (later phases) | API 18080, ML serving 18081, Prometheus 18090, Grafana 18300, web 18000 |

## Pinned versions (verified 2026-12-13 against registries / GitHub releases)
| Area | Pin |
|---|---|
| Solidity | solc 0.8.39, evm_version prague, via_ir |
| Foundry | v1.10.1 (Anvil container of the lite stack: v1.11.0) |
| OpenZeppelin | v5.7.0 (submodule) · forge-std v1.18.0 · Permit2 @ a9f1e5cd (canonical address 0x000000000022D473030F116dDEE9F6B43aC78BA3) |
| Uniswap v4 | v4-core v4.0.0 (submodule, interfaces and libraries only) |
| Aave | minimal interface from aave-v3-origin v3.7.0; Balancer not used (ADR-0024) |
| Rust | 1.100.1 (rust-toolchain.toml), edition 2024 |
| Rust crates | revm 43.0.3, alloy 2.8.0, tokio 1.54.2, crossbeam 0.8.5, rtrb 0.4.1, simd-json 0.19.0, rdkafka 0.40.0, prost 0.14.6, sqlx 0.9.1, redis 1.8.5, axum 0.8.9, proptest 1.12.0, criterion 0.8.2, tracing 0.1.44, opentelemetry 0.33.1 |
| Solana | Agave CLI 4.5.0 (CI; laptop has 4.1.2), cargo-build-sbf 4.5.0 (separate crate since Agave 4.5; CI `cargo install`s it), Anchor 1.2.2 (`solana-v4` cohort), pinocchio 0.12.0 (+ pinocchio-token 0.8.0, pinocchio-system 0.7.1), LiteSVM 0.18.4, proptest 1.12.0 (model-based fuzz, ADR-0020; Trident 0.12.0 and mollusk-svm not used); Yellowstone gRPC not used (ADR-0026) |
| Sui | CLI/framework testnet-v1.86.0 (docker image mysten/sui-tools:testnet-v1.86.1) |
| Kafka | apache/kafka 4.4.0 (KRaft); schema registry ghcr.io/aiven-open/karapace 6.2.4 |
| TimescaleDB | timescale/timescaledb 2.32.3-pg18 |
| Redis | 8.12.2-alpine |
| Python | 3.13 via uv; torch 2.15.0, fastapi 0.168.0, pydantic 2.14.4, onnxruntime 1.32.0, lightgbm 4.7.0, scikit-learn 1.10.0, mlflow 3.18.1, pyarrow 26.0.1, ruff 0.17.7, mypy 2.5.0, pytest 9.2.0 |
| C++ | C++20, GCC 15.2 (laptop) + Clang in CI, CMake 4.5.1, Ninja 1.13.2, GoogleTest 1.18.0, Google Benchmark 1.10.0, clang-tidy 23.1.6 |
| Web | Node 26 LTS (CI; laptop 22), pnpm 12.29.0, Next.js 16.5.1, React 19.3.1, Tailwind 4.3.5 |
| Analysis | Slither 0.11.6 (`uv tool install`), forge lint, Halmos 0.3.3 (Phase 11), gitleaks 8.30.1. Aderyn is retired upstream (ADR-0018) |

## Gotchas
- `sui move build` needs a client config once: `sui client --yes envs` creates `~/.sui/sui_config` (outside the repo).
- `apps/web/AGENTS.md` is written by `next dev`; keep it committed. Read `node_modules/next/dist/docs/` before Next.js code.
- Third-party GitHub Actions are pinned by commit SHA; first-party `actions/*` by major tag.

- Foundry: `forge lint` suppressions must sit directly above the line; when Slither also needs one, wrap the
  line in `forge-lint: disable-start/disable-end` and put the `slither-disable-next-line` comment directly above it.
- `forge coverage` needs `--ir-minimum` (via_ir); it misattributes `pause()`/`unpause()` as uncovered.
- With `via_ir`, `block.timestamp` is read once per function: in tests use `vm.getBlockTimestamp()` after a `vm.warp`.
- Free RPCs: `eth.drpc.org` has archive state but 100-block log ranges; `rpc.mevblocker.io` has old logs in wide ranges;
  publicnode keeps only recent state and logs.
- Solana: `contracts/solana` is its own Cargo workspace (excluded from the root one). Program-id keypairs live in
  `~/.config/hypermesh/solana-keys` (never in the repo); copy them into `contracts/solana/target/deploy/` before
  `anchor build`. CI and `make build-solana` use `cargo build-sbf`, which needs no keypairs.
- Anchor 1.2.2 + LiteSVM 0.18: use the `solana-v4` cohort (`default-features = false`), otherwise you get two
  incompatible `Pubkey` types. anchor-spl also needs `token_2022` for its constraint codegen.
- Build SBF programs with `--arch v3`: devnet rejects new v0-v2 programs (SIMD-0500). cargo-build-sbf 4.5.0 (CI) defaults
  to v3, the laptop's 4.1.0 to v0.
- Public RPCs balance over nodes that can be a block apart, so "block range extends beyond current head" is transient.
- Tests load `target/deploy/*.so`: rebuild the SBF programs after any program change, or the tests run stale code.

- Sui: use `scripts/test-sui.sh` (parallel groups, own build dirs). Move tests can't catch aborts, `test_scenario` can't
  take a shared object twice in one transaction, and the test clock can't go backwards, even across worlds in one test.
- Sui Prover runs in CI only (`sui-ci` job "formal specs"). `gitleaks dir` is very slow here because it reads the Rust
  `target` folders; `gitleaks git --staged` covers what is about to be committed.

- **Port 18545 may be another project's Anvil** (`agentrail-anvil` uses it too). Check `docker ps` before pointing
  anything at it. `hm-e2e` moves the chain's clock, so it has no default RPC and the script starts its own node.
- Kafka: a fenced transactional producer fails its sends with "purged"; the reason is only in `client().fatal_error()`.
- Every reader of a chain topic must use `KnownSchemas::read`, or readers disagree about which messages count.
- Public Solana devnet limits each RPC method to a few calls per second (429). `scripts/pipeline-testnet.sh` copes with it.
- `eth.drpc.org` drops a request now and then: use short timeouts and retries. It refuses `eth_getAccountInfo`. Bulk storage reads
  go through `eth_call` with a code override (`scripts/record-searcher.py`).
- `HM_CASES=n` shortens the v3 differential test while developing, `RAYDIUM_CASES=n` the Raydium one.
- The strategy exists three times (C++, Rust, Python) and must stay identical: change the spec first, then all three, then
  `scripts/backtest.sh --accept`. Never tune settings on the test days (docs/research/cex-dex-arbitrage.md).
- `rpc.mevblocker.io` serves 1,000-block log ranges, `eth.drpc.org` 1,000 blocks of fee history. Save finished parts.
- Coverage of threaded C++ needs `-fprofile-update=atomic`, or gcov reports negative counts.
- Anvil gives every block a new second, so instant mining runs its clock ahead of real time and of Solana and Sui.
  The harness uses instant blocks for setup only, then 1 s blocks.

## Commands
```bash
./scripts/install-toolchains.sh   # user-space toolchains (no sudo)
make help                         # all targets
make up                           # LITE stack: timescaledb + redis + anvil, waits healthy, runs smoke checks
make up-data / make up-sui        # add Kafka / Sui localnet only when a phase needs them
make up-pipeline                  # only timescaledb, redis, kafka and the schema registry
make pipeline                     # pipeline run with reorgs and crashes on its own Anvil (~2 min)
make searcher                     # searcher on recorded mainnet state, with reorgs (~20 s)
make backtest                     # 21 days of real data, all cross-checks (~2 min; needs `make up`)
make paper                        # paper trading on live data for 5 minutes
make svm-up / make svm-down       # native solana-test-validator on 18899
make down                         # stop this project's containers (volumes kept)
make lint / make test             # fast checks / unit tests at local depth
make secrets                      # gitleaks (run before every push)
make scorecard                    # regenerate README "By the numbers" from docs/SCORECARD.md
make bench                        # benchmark suites (per phase; publish only from benchmark machine)
```
EVM (`cd contracts/evm`): `FOUNDRY_PROFILE=local forge test` (fast) · `FOUNDRY_PROFILE=ci forge test` (10k fuzz, 1k×64 invariants, ~40 s)
· `FOUNDRY_PROFILE=gas forge test` (rewrites snapshots/IntentEscrow.json; commit intentional changes) · `forge lint -D warnings src`
· `FOUNDRY_PROFILE=fork forge test` (recorded mainnet state; set `ETH_RPC_URL=https://eth.drpc.org` for a live fork; after changing
those tests run `scripts/record-fork.py`) · `slither .` · `forge coverage --ir-minimum --no-match-coverage "(test|mocks|script)" --report summary`.
Solana: `make build-solana` then `make test-solana` (or `cd contracts/solana && cargo test -p hm-solana-tests -- --nocapture`
for the CU table; `PROPTEST_CASES=1000` for CI fuzz depth).
Sui: `make test-sui` (`SUI_SEEDS=n` for fuzz depth; CI: 200 on PRs, 1,000 on main/nightly).
Cross-chain: `make e2e DEST=solana` or `DEST=sui`, one at a time (`scripts/e2e.sh sui --intents 50` is ~1 min; reports in
`.local/e2e/`; `--serve 127.0.0.1:18100` keeps the chains up for the explorer and `hm`).
Per toolchain: `cd contracts/evm && FOUNDRY_PROFILE=local forge test` · `cargo test --workspace` ·
`cd contracts/sui && sui move test` · `cd ml && uv run pytest` · `cd apps/web && pnpm test`.

## Repo map
contracts/{evm,solana,sui} · crates/hm-* (Rust workspace) · cpp/backtester · pipeline/{indexer,kafka,consumers,migrations}
· ml/ · services/api (Axum) · apps/web (Next.js) · infra/ · benchmarks/ · docs/ · scripts/

## Conventions
- Conventional commits; one logical change per commit; branch `phase-N/topic`; PR to main; tag `phase-N-complete`.
- Never force-push main. Run `make lint` + `make secrets` before pushing.
- Every non-obvious choice → ADR in docs/DECISIONS.md. Every metric → docs/SCORECARD.md with source + conditions.
- Errors: typed (thiserror in libs), no `unwrap()` outside tests. Solidity: custom errors, NatSpec on externals.
- UI: tokens only (apps/web/src/styles/tokens.css); every number labelled LIVE TESTNET / SIMULATED / REPLAY / BACKTEST.
