# Architecture Decision Records

Format: context → decision → alternatives → trade-offs. Status: Accepted / Proposed / Superseded.
New ADRs are appended; superseded ones are kept and marked.

---

## ADR-0001: Execution scope: mainnet is read-only
**Status:** Accepted (2026-12-13)
**Context:** The project demonstrates MEV, trading and settlement skills. Real-fund execution would add
financial, legal and ethical risk and isn't needed to prove engineering quality.
**Decision:** Mainnet is used only for data ingestion (read-only RPC/WebSocket, public CEX feeds).
Execution targets are restricted to: local mainnet fork (Anvil), Sepolia, Solana localnet/devnet, Sui
localnet/testnet. Executor code refuses to sign for chain ids other than an explicit allowlist
(31337, 11155111, and the Solana/Sui test clusters); the check is unit-tested (Phase 7).
**Alternatives:** Small mainnet budget for "realism": rejected (real money, real victims, ToS risk).
**Trade-offs:** No real inclusion/competition data. Fork results are labelled SIMULATED, testnet results LIVE TESTNET.

## ADR-0002: Strategy ethics: no sandwiching or front-running of users
**Status:** Accepted (2026-12-13)
**Decision:** Allowed strategies: (1) atomic cross-DEX / cyclic arbitrage, (2) backruns of non-victim
state changes (e.g. oracle updates or swaps that already executed and left a cross-pool gap; the
strategy only acts *after* the triggering transaction), (3) liquidations of unhealthy lending positions.
Forbidden everywhere, including in simulation, tests, research notes and the backtester: sandwiching,
front-running or any ordering *ahead of* a user transaction to worsen its execution, JIT-liquidity
attacks on user swaps, and censorship. Code review rejects any bundle builder that places a searcher tx
before a third-party pending tx. A unit test in `hm-executor` asserts bundles never contain a foreign
tx followed by ours touching the same pool in a sandwich pattern (Phase 7).
**Trade-offs:** Smaller opportunity set; this is deliberate.

## ADR-0003: Solidity 0.8.39, evm_version prague, via_ir
**Status:** Accepted (2026-12-13)
**Context:** The brief says 0.8.28 "verify current versions". As of 2026-12-13 the latest is 0.9.0
(new major, breaking) and the latest 0.8.x is 0.8.39, supported by Foundry v1.10.1.
**Decision:** Our contracts use `pragma solidity 0.8.39` (exact). 0.9.0 is deferred until OpenZeppelin
v5.x and Uniswap v4 dependencies support it. Third-party sources compile with their own pinned pragmas
via Foundry's multi-version support. `evm_version = prague` (Uniswap v4 needs ≥ cancun for transient
storage; prague is supported by Anvil, Sepolia and mainnet).
**Alternatives:** 0.8.28 (older, misses fixes); 0.9.0 (ecosystem not ready).

## ADR-0004: Order format: ERC-7683-aligned, not claimed compliant
**Status:** Accepted (2026-12-13; re-verify at Phase 1 start)
**Context:** The ERC-7683 text on ethereum/ERCs (read 2026-12-13) is **Draft**, `requires: 7930`
(interoperable addresses), and was rewritten around a resolver/step model (`IResolver.resolve`,
`Call` steps, variable roles, payments). Most secondary sources still describe the earlier
`IOriginSettler` / `GaslessCrossChainOrder` interface, which is no longer in the spec.
**Decision:** HyperMesh defines its own EIP-712 order (chainId, escrow, nonce, deadline, input/output,
destination chain + ERC-7930-style destination address, minOutput, exclusivity) and ships an
`IResolver`-style adapter that maps our order into the 7683 resolved-order shape. Docs say
"ERC-7683-aligned (Draft spec as of <date>)", never "compliant".
**Trade-offs:** No plug-in interoperability with existing 7683 fillers until the spec stabilizes.

## ADR-0005: Trust model: M-of-N attestation committee behind a messaging adapter
**Status:** Accepted (2026-12-13)
**Decision:** Destination-chain fills are attested by an M-of-N committee of independent attester nodes
(separate secp256k1 keys) that each verify the fill at finality before signing a domain-separated message
(origin chainId, escrow address, intentId, destination chain, destination tx reference, output amount,
recipient). `SettlementVerifier` checks the signatures. Committee rotation is timelocked. This is a
**trusted-committee model for testnet**, not trustless; it is stated in README, THREAT_MODEL and UI.
Messaging sits behind an `IMessagingAdapter` so Hyperlane / Wormhole / LayerZero / CCIP can be added
(whichever has verified testnet support for all three chains) as an extension ADR.
**Alternatives:** Light clients (out of scope per brief); a messaging protocol from day one (none
verified yet for EVM + Solana + Sui testnets with our flow; revisit in Phase 4).

## ADR-0006: Money representation
**Status:** Accepted (2026-12-13)
**Decision:** Balances, amounts, prices and PnL use integer base units (`uint256` in Solidity, `u64`/`u128`
in Move/Solana, `u128`/`U256`/fixed-point `i128` in Rust, `int64` ticks + scale in C++). Floats are
allowed only in statistics/ML code in clearly separated modules (`hm-paper` analytics, `ml/`,
backtester analytics), never in settlement or execution paths. Settlement crates enable
`clippy::float_arithmetic = deny`.

## ADR-0007: Rust 1.100.1, edition 2024, default rust-lld linker
**Status:** Accepted (2026-12-13)
**Decision:** Pin Rust 1.100.1 (current stable) via `rust-toolchain.toml`. The brief asks for lld/mold;
since Rust 1.90, `x86_64-unknown-linux-gnu` links with the bundled `rust-lld` by default, so no system
linker (which would need sudo on the laptop) is required. `CARGO_BUILD_JOBS=2` and
`debug = "line-tables-only"` keep laptop memory and disk use low. sccache is not added yet (would add
a daemon on a memory-constrained box; revisit if build times hurt).
**Correction:** the Phase 0 proposal listed Rust 1.99.1 (the laptop's active stable). The registry check
on 2026-12-13 showed 1.100.1 is current stable, so we pin that.

## ADR-0008: Compose profiles; Solana validator runs natively
**Status:** Accepted (2026-12-13)
**Context:** Dev laptop: ~4.8 GiB visible to WSL, shared with two other sessions. Running Anvil +
solana-test-validator + Sui localnet + Kafka + TimescaleDB together needs ~5–6 GB.
**Decision:** Profiles `lite` (TimescaleDB, Redis, Anvil; the `make up` default), `data` (Kafka),
`sui` (Sui localnet), `full` (all). Each service has a `mem_limit`. Solana's validator runs natively
(`make svm-up`) because there's no official Agave container image and the native binary avoids an
extra layer. Host ports are 18xxx/19xxx, bound to 127.0.0.1, container prefix `hm-`, project name
`hypermesh`. The schema registry is added to `data` in Phase 6.
**Trade-offs:** `docker compose up` alone starts nothing (all services are profiled), so `make up` is the entrypoint.

## ADR-0009: Python 3.13 for ML
**Status:** Accepted (2026-12-13)
**Decision:** `requires-python = ">=3.13,<3.14"`, managed by uv. torch 2.15 ships 3.14 wheels, but 3.13 has
the widest coverage across the rest of the ML/serving stack (onnxruntime, lightgbm, mlflow). Re-evaluate
at Phase 9.

## ADR-0010: Console backend in Rust (Axum); ML serving stays FastAPI
**Status:** Accepted (2026-12-13)
**Decision:** `services/api` is an Axum service in the Rust workspace: it shares `hm-types` with the
relayer/indexer, avoids a second serialization contract, and makes the p95 < 100 ms cached target easier.
Typed OpenAPI via `utoipa` (verify version at Phase 10). The ML inference service stays FastAPI as the brief
requires (`ml/serving`).
**Alternatives:** FastAPI for both (one fewer language for the API, but duplicated domain types).

## ADR-0011: Repo structure deviations from brief §3
**Status:** Accepted (2026-12-13)
- `scripts/` added (installer, preflight, smoke, scorecard).
- `pipeline/indexer`, `pipeline/consumers`, `services/api` are members of the root Cargo workspace
  (crates `hm-indexer`, `hm-consumers`, `hm-api`). `contracts/solana` is excluded (own Anchor workspace).
- `ml/` uses a `src/hypermesh_ml` package layout; `features/ models/ training/ serving/` are kept as
  top-level folders for configs, model cards and service code as the brief lists them.
- `docs/ENVIRONMENT.md` and `docs/BENCHMARK_PLAN.md` added (brief §12).
- Design tokens live only in `apps/web/src/styles/tokens.css` (single source; a JSON mirror would drift).
  `docs/design/DESIGN_SYSTEM.md` documents them and the `/design-system` page renders them.

## ADR-0012: CI cost strategy
**Status:** Accepted (2026-12-13)
**Decision:** Each workflow is path-filtered and uses `concurrency` to cancel superseded runs. PR/push runs
do the fast path (fmt, lint, build, unit tests at modest depth). Full-depth fuzz/invariants, coverage,
mutation, sanitizers matrix and Lighthouse run on `schedule` (nightly) and `workflow_dispatch`. This keeps
a private repo within free Actions minutes; numbers in SCORECARD reference the run that produced them.

## ADR-0013: Shared global toolchains are not modified on the laptop
**Status:** Accepted (2026-12-13)
**Decision:** The laptop has Solana CLI 4.1.2 and Node 22 installed globally and shared with sibling
projects. We don't upgrade them; CI pins Agave 4.5.0 and Node 26 LTS. Anything version-sensitive is
verified in CI. The installer only adds missing user-space tools (Sui, CMake, Ninja, clang-tidy/format).

## ADR-0014: Clang toolchain only in CI
**Status:** Accepted (2026-12-13)
**Decision:** No sudo on the laptop → no system Clang. Locally: GCC 15.2 + clang-tidy/clang-format
from PyPI wheels. CI builds the backtester with both GCC and Clang and runs ASan/UBSan and TSan.

## ADR-0015: Fork execution demo uses labelled, induced state when no organic opportunity exists
**Status:** Accepted (reviewer approved 2026-12-13)
**Context:** At a pinned mainnet block, organic cross-DEX arbitrage and liquidatable Aave positions are
rare (competition removes them). Faking detection would violate the no-fake-data rule.
**Proposal:** (1) Always report the detector's real results on historical fork windows (precision/recall vs
a brute-force oracle), including "0 profitable opportunities" if that's the truth. (2) For the execution
demo, create the opportunity on the fork with a labelled test-account action (a large swap from an Anvil
account, or an oracle price override for liquidation), then detect, simulate and execute it. UI badges it
SIMULATED · INDUCED STATE.

---

## ADR-0027: Searcher design (Phase 7)
**Status:** Accepted (2026-12-25)
1. **Act on finished blocks, not on the mempool.** ADR-0002 allows only gaps that already exist. Without pending
   transactions there is nothing to front-run by mistake. It also closes A8: no pending stream is needed.
2. **Bundles that can't hold a foreign transaction.** Stricter than ADR-0002, which would allow a backrun in one bundle. The
   check recovers the signers from the raw bytes, so it doesn't depend on the strategy being right.
3. **Own pool math, revm as the judge.** The math is fast enough to try many sizes; revm runs the real contracts. If they
   differ by one unit, nothing is sent.
4. **All ticks of a pool in memory.** A partial view would need a rule for leaving it. The five pools have about 3,000 ticks.
5. **Logs by block hash after each header,** instead of a log subscription, whose order relative to headers isn't guaranteed.
   Costs one request per block.
6. **No ring buffer.** Everything runs in one task per block, so there is no second thread to hand data to. LL-6 has nothing
   to measure until a feed with a higher rate exists (exchange data).
7. **Recorded state instead of a live fork in CI.** Free archive nodes drop requests. `scripts/record-searcher.py` makes the
   recording from mainnet.
8. **revm crates and the math are optimized in debug builds,** because the differential tests execute millions of EVM instructions.
9. **A1 and A2 stay unproven:** the Flashbots Sepolia relay didn't answer (connection failed, 2026-12-25) and Jito was not tried.

## ADR-0028: Backtester and paper engine (Phase 8)
**Status:** Accepted (2026-12-25)
1. **One strategy: CEX/DEX arbitrage,** the only one the brief allows in the backtester but not in the searcher. It needs both of
   our data sources. It loses, and the result stays as it is (docs/research/cex-dex-arbitrage.md).
2. **Real data that costs nothing:** Binance's public trade files, checked against pinned checksums and downloaded by each user,
   because their terms on redistribution are unclear; and swaps from free nodes, stored in the repository.
3. **No historical order book.** It isn't free. The backtest fills at the last trade plus slippage; the paper engine takes from the
   live book. Both paths are in all engines that need them.
4. **The same rules three times** instead of one engine with bindings. An error would have to be made three times in the same way.
   Exact integers make the comparison strict: one unit of difference fails CI.
5. **The clock runs on slots, not on events.** Decisions happen at fixed times and see only earlier events, which makes
   look-ahead testable.
6. **Header-only C++ without dependencies,** except for tests. Parquet or Arrow would add a large build for no gain here.
7. **Paper sessions end on any feed problem** instead of reconnecting. A strategy must not act on a price that stands still.

## Open assumptions (verify at the phase noted)
| # | Assumption | Verify in | Fallback |
|---|---|---|---|
| A1 | Flashbots Sepolia relay (`relay-sepolia.flashbots.net`) accepts signed `eth_sendBundle`; a forum report shows signature errors | 7: no answer on 2026-12-25 | local `eth_callBundle` simulation + documented gap |
| A2 | Jito block engine exists on testnet, not devnet | not tried (ADR-0027) | bundle format implemented + unit-tested; live only on testnet |
| A3 | Trident 0.12.0 supports Anchor 1.2.x | 2 | cargo-fuzz harness over LiteSVM |
| A4 | Move Prover is no longer bundled with the Sui CLI; the external sui-prover is the current path | 3 | publish which specs run; Move unit/property tests for the rest |
| A5 | Orca Whirlpool (or another CLMM) is usable on devnet / clonable to localnet | 2/5 | localnet with cloned mainnet accounts |
| A6 | DeepBook v3 (or another DEX) available on Sui testnet | 3 | our own orderbook module as the venue |
| A7 | Uniswap v4 PoolManager deployment on Sepolia | 5 | fork tests against the mainnet PoolManager |
| A8 | Free public RPC offers no reliable mainnet pending-tx stream | not needed (ADR-0027) | fork mempool + any public WS that allows it; documented |
| A9 | Schema registry choice (Karapace vs Confluent Schema Registry; licence trade-off) | 6 | resolved: Karapace, ADR-0026 |

---

## ADR-0016: Intent core design choices (Phase 1)
**Status:** Accepted (2026-12-13)
1. **Claim step with bond lock.** A solver must `claim` (lock a bond) before it can be paid. This makes
   "failed to fill after accepting" objectively slashable and binds the payee: the attested fill must
   name the claiming solver. Alternative: open settlement to any filler (no accountability for timeouts).
2. **Cancel only before a claim.** The brief allows cancelling "before a fill is attested"; we are
   stricter. Once a solver has claimed, it may already be paying out on the destination, so a user
   cancel would let users grief solvers. After a claim the user's exits are refund (deadline + grace,
   with the solver's bond as compensation) or a reported invalid fill.
3. **Settlement grace window** (`settlementGrace`, 10 min–7 days; 1 h in tests). A fill made before
   `fillDeadline` can still be settled during the grace period, so a timely solver doesn't lose a race against
   `refund` while attestations are collected.
4. **Slashed bonds go to the affected user**, not a treasury: objective harm, direct compensation.
5. **Double-claim attempts revert and aren't slashed** (a revert can't carry a state change). See
   docs/specs/slashing.md.
6. **Stored state is minimal** (status + solver); callers pass the full order (emitted in `IntentOpened`),
   and the escrow re-derives the id. Cheaper storage; relayers and indexers already need the order.
7. **Input tokens are allow-listed** and transfers are balance-delta checked (rejects fee-on-transfer and
   rebasing tokens that would break solvency).
8. **ERC-7683 resolver adapter deferred to Phase 4** (SDK/relayer work), per ADR-0004. Re-read on
   2026-12-13: the spec is still Draft with the resolver/step model.

## ADR-0017: Lint and static-analysis exclusions
**Status:** Accepted (2026-12-13)
`forge lint` excludes `block-timestamp` and `require-revert-in-loop` project-wide: deadlines are
time-based by design (validator skew of seconds is irrelevant for minute-to-day windows), and fail-fast
reverts in signature loops are intended. Slither findings are triaged one by one in
docs/security/slither-triage.md with inline suppressions; CI fails on any untriaged medium/high finding.

## ADR-0018: Aderyn is retired; replaced by Slither + forge lint (re-evaluate in Phase 11)
**Status:** Accepted (2026-12-13)
**Context:** The brief requires Slither + Aderyn. On 2026-12-13 the official Aderyn v0.6.8 installer
prints "Aderyn has been retired and is no longer maintained. Official CLI installation and update
downloads have been withdrawn". No binaries are published, and there's no crates.io package.
**Decision:** Use Slither 0.11.6 (CI-gated) plus Foundry's built-in `forge lint` with `-D warnings`
(CI-gated) as the second analyzer. In Phase 11, evaluate a maintained third analyzer (e.g. Wake) and
Halmos symbolic checks for "settles at most once" and solvency.
**Rejected:** building the retired Aderyn from source (unmaintained detectors give false assurance).

## ADR-0019: Solana program design choices (Phase 2)
**Status:** Accepted (2026-12-13)
1. **Anchor 1.2.2 with the `solana-v4` crate cohort**, so that program types line up with LiteSVM 0.18.4
   (both use `solana-address` 2.x). Programs use **edition 2021**: Anchor's macros and the SBF platform
   tools (rustc 1.95) target it. The host-side test crate shares the workspace.
2. **Verifier folded into the escrow.** The committee lives in `EscrowConfig`. On EVM a separate
   verifier is cheap; on Solana it costs a CPI and extra accounts in a 1,232-byte transaction.
3. **One committee across chains:** attesters use secp256k1 keys everywhere, and Solana verifies them with
   the `secp256k1_recover` syscall (25,000 CU per signature), with explicit low-s and ascending-signer rules.
   Max 16 signers. A legacy transaction fits about 5 signatures; larger thresholds need address lookup tables.
4. **The user signs `open` directly** (a relayer may pay fees and rent). Off-chain-signed Solana orders
   (ed25519 precompile, gasless) are deferred to Phase 4 with the SDK.
5. **Intent accounts are never closed**: the PDA is the replay guard for the intent id and its
   attestations. Cost: about 0.003 SOL of rent per intent (282 bytes). Revisit with a nonce bitmap if it matters.
6. **Classic SPL Token only** (`Program<Token>`, `Account<Mint>`). Token-2022 transfer fees and transfer
   hooks would break the solvency and reentrancy assumptions. Allow-listing Token-2022 mints needs its own review.
7. **Payouts go to any token account owned by the right party** (not a fixed ATA), so a closed account
   can't block refunds. The slash recipient may be the same account as the refund account (`dup`).
8. **Initialization is gated on the program upgrade authority** (ProgramData), which prevents init front-running.
9. **Program ids** are keypairs generated for this project and stored outside the repo
   (`~/.config/hypermesh/solana-keys`, mode 600). Only the public keys are committed.
10. **Build tool:** since Agave 4.5.0 the release tarball no longer ships `cargo-build-sbf`. It's
   published separately (`anza-xyz/cargo-build-sbf`, crates.io 4.5.0, verified 2026-12-13). CI installs that
   exact version with `cargo install --locked`. The laptop keeps the 4.1.0 that came with Agave 4.1.2 (ADR-0013).
11. **Pinocchio variant**: `open` only, same instruction data, account layouts, checks and event, for a
   CU comparison. It's not wired into the production flow (its fixture accounts are owned by itself).

## ADR-0020: Model-based stateful fuzzing instead of Trident (Phase 2)
**Status:** Accepted (2026-12-13)
**Context:** The Phase 2 gate asks for "Trident (or documented equivalent)". Trident 0.12 needs its own
toolchain and generated harness. On the 8 GB shared laptop it adds a second heavy build, and Trident's
value is mainly random instruction sequencing plus invariants.
**Decision:** proptest-driven **model-based** fuzzing over LiteSVM (`tests/tests/integration/stateful_fuzz.rs`):
random sequences of up to 48 actions across 14 action types (including forged and replayed attestations),
each checked against a reference model (expected success or failure), then INV-1..6 asserted after every step.
CI runs 256 cases on PRs and 1,000 on main and nightly. This is stronger than invariant-only fuzzing because
any divergence between model and chain fails. We checked that it catches injected bugs: a wrong refund
deadline and a wrong slash amount were both caught within 64 cases. It runs the real SBF binaries, not host builds.
**Rejected for now:** Trident (re-evaluate in Phase 11 for coverage-guided fuzzing of instruction data),
and Mollusk (single-instruction harness; LiteSVM covers multi-instruction flows and CPIs).

## ADR-0021: Zero budget
**Status:** Accepted (reviewer decision, 2026-12-22)
**Context:** The reviewer does not want to spend any money on this project. BENCHMARK_PLAN.md assumed a rented
machine, and Phase 12 assumed backend hosting that might cost money.
**Decision:** Nothing paid, and no trials that need a card and can start billing. The repo stays public, so
standard GitHub-hosted runners are free. Testnet tokens come from faucets, RPC from free tiers. No machine is rented.
**Consequences:**
- Scorecard rows with `Source = bench` can't be measured as planned. **Proposed, to confirm before Phase 7:** measure
  them on a GitHub-hosted runner with at least 5 runs and the spread, labelled "shared CI runner", and never present
  them as dedicated-hardware numbers. Rows whose noise makes them meaningless stay "not yet measured".
- LL-3 (< 1 ms p99) and other latency targets may be missed on shared runners. They are reported as measured.
- Phase 12 hosting must fit free tiers. If the always-on services don't, the public demo uses REPLAY data
  (labelled) and the full stack runs locally with `make up`.

## ADR-0022: Sui Move design choices (Phase 3)
**Status:** Accepted (2026-12-22)
1. **One shared object per intent.** The `Intent` holds the escrowed `Balance<T>` and the `Bond<S>` themselves.
   Solvency (INV-1) holds per object by construction, and after `open` a transition only reads the `Escrow`, so
   unrelated intents don't contend. Alternative: a table inside one shared escrow (every intent would serialize).
2. **Derived objects as replay guard.** Intent and solver-account ids are derived from (parent, key) with
   `sui::derived_object`, the equivalent of a PDA. A used key stays recorded in the parent, so an order can't be reopened.
3. **The bond is a linear resource.** `Bond` has no `drop`, and only `release` and `slash` consume it. Both are
   `public(package)`, which replaces the "bound escrow authority" check of the EVM and Solana registries.
4. **Capabilities instead of admin addresses.** `SetupCap` (consumed once) prevents initialization front-running;
   `AdminCap` is transferable. Trade-off: no two-step admin transfer; sending the cap to a wrong address loses it.
5. **Same byte encoding as Solana** for intent ids and attestations. Sui's `ecrecover` hashes the message itself, so
   the contract passes the preimage; attesters still sign the same 32-byte digest. Golden vectors made with
   Foundry's `cast` are checked by both test suites.
6. **Token id of a Sui coin** = keccak256 of its canonical type string. EVM and Solana orders use it as `outputToken`.
7. **Order book: bitmap of ticks + linked FIFO levels**, with prices in ticks and quantities in lots so trades are exact.
   A sorted vector of levels was rejected: it costs O(n) and can be filled with dust levels to block the book.
8. **`&Clock` parameters are kept** although framework 1.86 adds `clock::borrow()`; both are supported, and the
   pinned prover bundles its own framework version.
9. **Prover:** external Sui Prover 3.1.1 (assumption A4 confirmed), pinned by Homebrew tap commit, CI only. Specs are in
   the sibling package `contracts/sui/specs`, which is never published.
10. **Fuzzing limit:** Move tests can't catch an abort, so the fuzz tests skip illegal actions instead of trying them
    (weaker than ADR-0020). Every abort code has its own negative test.
11. **Open before any deployment (Phase 4):** the package upgrade policy. Old package versions stay callable on shared
    objects, so an upgradeable release needs a version field; an immutable one doesn't.

## ADR-0023: Cross-chain settlement design (Phase 4)
**Status:** Accepted (2026-12-24)
1. **A fill program on each destination** instead of plain transfers. A transfer doesn't say which intent it is for, and
   can't be limited to one per intent. Alternative: memo plus transfer, rejected because attesters would have to parse
   arbitrary transactions.
2. **The solver authenticates the fill with its EVM key**, checked on the destination (docs/specs/fills.md). Otherwise a
   third party could get an honest solver slashed.
3. **Attesters accept only (intent, solver, domain)** in a request and read everything they sign themselves.
4. **Stateless services.** The origin escrow and the fill records are the database, so crash recovery is a re-read.
   Trade-off: a restart rescans events from the deployment block, which needs an indexer or snapshots at large scale.
5. **Solana `destinationTxRef` is the record address**, replacing "sha256 of the signature" (comment in `IntentTypes.sol`).
6. **Sui package is published immutable** (closes ADR-0022 item 11). Old versions of an upgradeable package stay callable
   on shared objects, and users would have to trust the upgrade key. Trade-off: a bug needs a new package, and open
   intents finish on the old one. The EVM contracts have the same policy.
7. **Own thin JSON-RPC client for Solana** instead of `solana-client`, which pulls in most of the validator's network
   stack. Sui uses the official Rust SDK crates (0.5.0).
8. **Signing is limited to chain ids 31337 and 11155111** in `hm_chains::evm::connect` (ADR-0001).
9. **Known limits:** competing relayers can both pay gas for the same settlement; only one succeeds. Only EVM-origin
   intents are relayed; the Solana and Sui escrows are complete but have no relayer path yet.
10. **Deferred again:** the ERC-7683 resolver adapter (ADR-0004) and signed, gasless orders on Solana. Neither is needed
    for the settlement path, and both need a user-facing client first (Phase 10).

## ADR-0024: DeFi modules (Phase 5)
**Status:** Accepted (2026-12-24)
1. **Flash funding from the Uniswap v4 PoolManager.** Taking and returning tokens within one `unlock` is free, and v4
   swaps happen in the same callback. Alternatives: Aave flash loans cost a fee, and Balancer would add a dependency.
   Balancer v3 is therefore not used.
2. **Typed hops instead of arbitrary calls.** `FlashExecutor` can only swap on Uniswap v2, v3 and v4. A mistake or a
   stolen searcher key can't be turned into approvals or calls to other contracts. Trade-off: a new venue needs a new
   contract.
3. **Profit or revert, measured by balance.** Zero profit reverts as well. Losses revert with `Loss` before the repayment,
   because USDT burns all remaining gas on a failed transfer.
4. **The contracts refuse to deploy under chain id 1** (ADR-0001). Fork tests run mainnet state under chain id 31337.
5. **VolatilityFeeHook** has no owner, no funds and no hook fee; threat notes in docs/security/volatility-fee-hook.md.
6. **v4-core is pinned to v4.0.0** and only its interfaces, types and libraries are compiled. Tests install the deployed
   mainnet PoolManager bytecode, as with Permit2, because its source needs solc 0.8.26. v4-periphery is not needed.
7. **Fork tests use block 26,564,000**, recorded by `scripts/record-fork.py` as the accounts and slots the tests read,
   because free RPCs throttle CI. With `ETH_RPC_URL` they run on a live fork and must give the same profits. The liquidation is of a real position that was liquidated
   on mainnet one block later. The arbitrage is induced by a labelled test account (ADR-0015).

## ADR-0025: Testnet deployment (brought forward from Phase 12)
**Status:** Accepted (reviewer asked for it on 2026-12-24)
1. **Scope:** the settlement path only, on Sepolia, Solana devnet and Sui testnet. The DeFi contracts and the Solana and Sui
   escrows stay undeployed, because no service uses them yet.
2. **Test tokens without value.** Sepolia uses `MockERC20`, whose `mint` is open to everyone, and devnet a mint of our own.
3. **One operator.** All three attester keys and the solver, relayer and owner keys are throwaway keys on one laptop, and the
   services run only during a measurement. The 2-of-3 committee shows the mechanism, not real decentralization.
4. **SBPF v3** for all Solana programs, because devnet rejects new v0-v2 programs (SIMD-0500).
5. **Latency (XC-1, XC-2) is recorded as `dev laptop`** and not published, like every latency (ADR-0021), although block times
   and finality of the public chains dominate it.
6. **Open for Phase 12:** source verification on explorers, hosted services, separate operators.

## ADR-0026: Data pipeline design (Phase 6)
**Status:** Accepted (2026-12-25)
1. **Linked blocks and explicit rollbacks** (docs/specs/pipeline.md) instead of one message per event with a confirmation
   depth. Every message names the block before it, so a consumer detects a loss itself. Waiting for confirmations would
   delay every event by minutes and still need a reorg path.
2. **The topic is the indexer's only state.** A separate cursor could disagree with what was published. Kafka transactions
   make each step atomic and shut out a second indexer.
3. **Sinks store their position with the data** instead of using Kafka consumer offsets. That gives exactly-once results
   without a distributed transaction. Trade-off: no consumer groups, so a chain's stream isn't split over processes.
4. **One partition per chain,** because order matters. Throughput is per chain, and far above what any chain here emits.
5. **Karapace 6.2.4 as the schema registry** (Apache 2.0, closes A9). Confluent's is under the Community License. The API is
   the same. The image is large (2.45 GB on disk, about 120 MB of memory).
6. **Protobuf compiled with `protox`,** so no `protoc` is needed.
7. **Solana fills come from the record accounts,** not from logs: nodes cut off long logs, and a transaction could use that to
   hide its event. Records are never changed or closed.
8. **Dead letters are a TimescaleDB table,** written in the same transaction as the position, and not a Kafka topic, which
   could fail separately. Redis only counts them.
9. **Redis runs with `noeviction`** (was `allkeys-lru`). Eviction would remove parts of the state without a trace; the sink
   limits its own size.
10. **Polling, not subscriptions.** It works with every free RPC and has one recovery path. Trade-off: up to one poll interval
    of extra latency.
11. **Not used from the plan:** Yellowstone gRPC, because no free endpoint exists (ADR-0021).
