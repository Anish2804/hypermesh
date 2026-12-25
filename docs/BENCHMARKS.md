# Benchmarks: methodology and results

This file holds, per published number: the command
to reproduce, hardware/OS/CPU/governor/pinning, versions, git SHA, date, sample size, warmup, and what
is excluded. Missed targets are published with the real number and an explanation.

## General methodology
- **Clocks:** internal latency uses monotonic clocks (`Instant` / `clock_gettime(CLOCK_MONOTONIC)`,
  or calibrated TSC where available) stamped at source receive, normalize and decision. Network time
  is excluded and stated as excluded.
- **Distributions:** HDR histograms; report p50 / p99 / p99.9 / max and the sample count. No averages
  without percentiles.
- **Repetition:** ≥ 5 runs after warmup; report the median run and the run-to-run spread.
- **Machines:** only `bench` machine results are published (docs/BENCHMARK_PLAN.md). `dev laptop`
  results are kept for regression checks only, labelled as such (WSL2 timer caveats in docs/ENVIRONMENT.md).
- **No tuning to fit targets:** parameters are fixed before the run, and all runs are reported.

## Suites (added per phase)
| Suite | Phase | Command | Status |
|---|---|---|---|
| Normalizer and log-to-decision hot path | 7 | `make bench` → `benchmarks/hotpath` | implemented |
| Searcher, block to trade | 7 | `HM_PROFILE=release make searcher` | implemented |
| Kafka end-to-end | 6 | `HM_PROFILE=release make pipeline` | implemented |
| Backtester replay | 8 | `make backtest`, then `make bench` → `benchmarks/backtester` | implemented |
| k6 API load | 11 | `benchmarks/k6` | not implemented |
| Chaos | 11 | `make chaos` | not implemented |
| Solana compute units | 2 | `make test-solana` (`cu::compute_unit_table`) | implemented |

## Results

### OPS-1 make up cold start (dev laptop)
- **Command:** `time make up` (lite profile: TimescaleDB, Redis, Anvil; includes the smoke checks).
- **Machine:** dev laptop (WSL2, 4 vCPU, 4.8 GiB, Docker Engine 29.7); not a benchmark machine; unpublished.
- **Date / SHA:** 2026-12-13; first run on the Phase 0 working tree, second on fresh clone of `12e3e80`.
- **Results (n = 1 each):** 167 s with all three images pulled for the first time (network-bound; a Sui
  download was running concurrently); 6 s from a fresh `git clone` with images already cached and the
  data volume deleted first.
- **Excluded:** toolchain installation (`scripts/install-toolchains.sh`).

### SOL-2 Solana compute units per instruction (CI)
- **What:** compute units consumed per instruction, from `cu::compute_unit_table`
  (contracts/solana/tests/tests/integration/cu.rs). CU are counted by the program runtime, not timed, so they
  don't depend on machine speed. They **do** depend on the program binary (compiler / `cargo-build-sbf`
  version) and on input bytes where the program searches for a PDA bump.
- **Where:** GitHub Actions `solana-ci`, [run 49119162011](https://github.com/Anish2804/hypermesh/actions/runs/49119162011),
  2026-12-13. Toolchain: Agave 4.5.0 runtime (LiteSVM 0.18.4), cargo-build-sbf 4.5.0, Anchor 1.2.2, Pinocchio 0.12.0.
- **Method:** fixture = 3-of-5 committee, SPL Token classic mints, one registered solver. Each lifecycle
  instruction is measured once. `open` is measured on 64 orders per program, because creating the intent PDA with
  its canonical bump costs about 1,500 CU per extra bump iteration, and that depends on the intent id. The comparison
  uses the **minimum** (first bump valid), which is the like-for-like, reproducible number. Medians and maxima are
  reported alongside it.
- **Equivalence of the Pinocchio variant** (so the comparison is fair): same instruction data, the same 11 accounts
  in the same order, the same checks and error codes, byte-identical account layouts (Anchor deserializes its intent),
  the same event bytes, the same token CPI and balance-delta check (`cu::pinocchio_open_matches_anchor_behaviour`,
  `cu::pinocchio_discriminators_match_anchor`).

| Instruction | CU |
|---|---|
| `open`, Anchor (min of 64; median 23,867, max 29,867) | 23,867 |
| `open`, Pinocchio (min of 64; median 13,261, max 22,261) | 11,761 (**49.3%** of Anchor, 50.7% saved) |
| `claim` (locks bond via registry CPI) | 26,336 |
| `settle`, 3-of-5 secp256k1 attestation | 111,350 |
| `settle`, 5-of-5 | 162,135 |
| `report_invalid_fill`, 3-of-5, refund + slash | 122,482 |
| `cancel` | 20,582 |
| `refund` (unclaimed) | 20,771 |
| `refund_claimed` (refund + slash) | 45,254 |

- **Reading it:** attestation verification dominates `settle`: each `secp256k1_recover` syscall costs 25,000 CU
  (about 75,000 of the 111,350 at 3-of-5). Every measured instruction fits the default 200,000 CU per instruction. A settle
  with 7 or more signatures (about 187k at 6, 212k at 7) needs a compute-budget instruction. The Anchor
  overhead on `open` is mostly account deserialization and validation plus the borsh instruction decoding.
- **SBPF version:** v3. cargo-build-sbf 4.5.0 builds v3 by default, and CI passes `--arch v3` explicitly since 2026-12-24.
  [Run 51658626638](https://github.com/Anish2804/hypermesh/actions/runs/51658626638) reproduces the table, apart from the
  variance below.
- **Variance seen:** `claim` pays the same 1,500 CU per extra bump iteration (41,336 in that run, 10 iterations more).
  `report_invalid_fill` and `refund_claimed` vary by tens of CU between runs (input-dependent
  comparisons). A dev-laptop build with cargo-build-sbf 4.1.0 gives Pinocchio `open` = 11,998, a different binary,
  so it's not comparable with the CI number above.

### Phase 6: data pipeline (dev laptop, 2026-12-25, not published)
`HM_PROFILE=release scripts/pipeline.sh --depth 20 --repeat 1 --latency-blocks 300 --load-events 1000000`, all services, Kafka,
TimescaleDB and the chain on one 8 GB laptop (WSL2).
| Metric | Result | How it is measured |
|---|---|---|
| Block → TimescaleDB | p50 24 ms, p95 41 ms, max 157 ms | wall clock before `evm_mine` to `pg_xact_commit_timestamp` of the block's row; 300 blocks, 100 ms apart |
| Block → Redis | p50 20 ms, p95 33 ms, max 150 ms | same start, to the server time in the script that writes the block |
| Kafka → TimescaleDB | 37k events/s (**target 50k missed**) | 1M synthetic (SEED) events, 100 per block, published before the sink starts; first to last commit |
| Hourly dashboard query | p50 0.9 ms, p95 2.0 ms | 200 runs over `events_hourly`, one week |
| Backfill, Sepolia | 490 blocks/s | 4,853 blocks, 109 events, free public RPC, 2,000-block ranges; start to "caught up" |

- **Latency is a local best case:** a local chain polled every 20 ms. On a public chain the poll interval (500 ms by default)
  and the node's own delay come on top.
- **Throughput:** debug builds reached 43k to 50k in shorter or other runs, and the release build isn't faster, so the limit is
  the single database writer (two indexes, JSON) and not our code. `COPY` instead of `unnest` or one writer per chain
  would be the next steps. Real load is far lower: the busiest stream here has about 100 events a day.
- **On the CI runner** (shared, 2M events, also not published): 61k events/s, block → TimescaleDB p95 32 ms, → Redis p95 27 ms.
- **One run each,** not the five the methodology asks for, so treat these as an order of magnitude.

### Phase 7: searcher (dev laptop, 2026-12-25, not published)
Machine: i5-1135G7, 4 vCPU, WSL2, no core pinning, other containers running.

**Hot path** (`cargo bench -p hm-strategies --bench hot_path`): 1,071 raw logs of 100 mainnet blocks, already in memory, 39 counted
passes per run after one warm-up pass, 5 runs. Network and queueing are excluded.
| Metric | Median run | Range over 5 runs |
|---|---|---|
| Normalize one log | p50 0.86 µs, p99 2.4 µs, p99.9 8.3 µs | p99 2.0 to 3.6 µs |
| Normalizer throughput, one core | 1.33M msg/s | 1.11M to 1.61M |
| Raw log → decision over all pairs with that pool | p50 42 µs, p99 0.43 ms, p99.9 0.72 ms | p99 0.42 to 0.52 ms |

**Block to trade** (`HM_PROFILE=release scripts/searcher.sh`, 3 runs of 78 trades, middle run by p50), from the arrival of the block header:
| Until | p50 | p95 |
|---|---|---|
| Market up to date (one request for logs) | 0.3 ms | 0.6 ms |
| Best trade known | 0.7 ms | 1.1 ms |
| Confirmed in revm | 10.1 ms | 14.5 ms |
| Accepted by the node | 10.8 ms | 15.7 ms |

Almost all of the simulation time is state read from the node, slot by slot, because every block starts with an empty cache. The
node is on the same machine; a remote one would be far slower. Keeping the pools' state between blocks is the obvious next step.

### Phase 8: backtester (dev laptop, 2026-12-25, not published)
Machine as in Phase 7. Logs are in memory; reading files is excluded. Google Benchmark, 5 repetitions, median (range).
| What | Events/s |
|---|---|
| One run, 21 days, 8,569,272 events | 262M (228M to 265M) |
| One run, 2 minutes of live data, 15,417 events, mostly order book changes | 19M (coefficient of variation 8%) |
| Sweep of 60 settings, 1 thread | 246M (203M to 256M) |
| Sweep, 2 threads | 354M (328M to 406M), 1.4 times one thread |
| Sweep, 4 threads | 593M (445M to 600M), 2.4 times one thread |

The first number is far above the target of 1M because almost every event is a trade that only replaces the last price. The
second is closer to what an order book strategy would see. The laptop has 4 cores with 8 threads, of which WSL gets 4, so the sweep
can't scale fully.

**Paper engine, live** (2 minutes, 10 blocks): the state of a block arrived 2.4 s (median) and 3.7 s (p95) after the block's time. The
backtest assumes 4 s.
