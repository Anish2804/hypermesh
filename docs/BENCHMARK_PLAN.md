# Benchmark plan (benchmark machine)

> **Superseded in part by ADR-0021 (zero budget, 2026-12-22): no machine will be rented.** The metric list, the run
> procedure and the reporting rules below still apply, on free GitHub-hosted runners with that source stated.

Nothing is rented or bought without the reviewer's explicit approval and a fresh price quote.
The prices below are **planning estimates from 2026-12-13 knowledge and must be re-quoted** before approval.

## Metrics that need the benchmark machine
| Scorecard IDs | Why not laptop / CI |
|---|---|
| LL-1..LL-4, LL-6 (normalizer, tick-to-decision, revm sims, ring-buffer stress) | needs stable clocks, pinned cores, governor = performance |
| BT-1 and parameter-sweep scaling | needs ≥ 8 dedicated physical cores |
| DP-1..DP-3, DP-6, DP-7 (pipeline throughput/latency, Timescale queries, backfill) | Kafka + Timescale + indexer together exceed laptop RAM |
| ML-4 (inference latency) | stable CPU |
| API-1/2 (k6), FE soak (30 min), OPS-4 heavy chaos | sustained load |
| XC-1/2 stage breakdown (relayer/attester internal timings; network excluded) | quiet host |

## Recommended machine
- **Preferred:** bare-metal or dedicated-core host, ≥ 8 physical cores (16 threads), ≥ 32 GB RAM, NVMe,
  Ubuntu LTS, x86_64 with invariant TSC (`grep constant_tsc /proc/cpuinfo`).
- **Options to quote:** (a) Hetzner dedicated (AX-line, monthly + setup fee, cancel after use);
  (b) AWS `c7i.4xlarge` or similar on-demand dedicated-vCPU instance (hourly); (c) a bare-metal
  instance (`*.metal`) only if virtualization jitter shows up in (b).
- **Estimate:** ~10–14 machine-hours in total, spread over Phases 7–11 (≈ 3 sessions).
  Indicative cost: low tens of USD on hourly dedicated-vCPU instances; more for bare metal.

## Pre-flight checklist (do before paying for time)
1. All benchmark code merged on main, `make bench` passing locally in `--quick` mode, CI green.
2. Benchmark datasets prepared and checksummed (replay logs, Parquet), uploaded or reproducible by script.
3. Docker images built and pushed (or build script tested) so setup takes < 15 min.
4. `benchmarks/run.sh` writes raw results + machine info (`lscpu`, kernel, governor, versions, git SHA) to `benchmarks/results/`.
5. Exact command list below rehearsed on the laptop with `--quick`.

## Session procedure (`make bench` on the machine)
1. Provision; record `lscpu`, `uname -a`, `cat /sys/devices/system/cpu/cpu*/cpufreq/scaling_governor`, memory, disk.
2. `sudo cpupower frequency-set -g performance`; disable turbo for latency runs (record the choice); isolate cores (`isolcpus` / `taskset`).
3. `./scripts/install-toolchains.sh` (pinned versions) and `make up-full`.
4. Warm up, then run each suite ≥ 5 times; report median and spread (p50/p99/p99.9 plus run-to-run variance).
5. Copy `benchmarks/results/<date>-<sha>/` back, commit summaries (not raw multi-GB data), update SCORECARD with `Source = bench`.
6. Tear down the machine the same day.

## What every published number states
Hardware, OS/kernel, CPU governor/pinning, toolchain versions, git SHA, date, sample size, warmup,
and exclusions (e.g. "network time excluded: internal monotonic timestamps from receive to decision").
