# Benchmarks: methodology and results

No benchmark results exist yet (Phase 0). This file holds, per published number: the command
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
| Normalizer throughput / latency | 7 | `make bench` → `benchmarks/normalizer` | not implemented |
| Tick-to-decision hot path | 7 | `benchmarks/hotpath` | not implemented |
| revm simulation throughput | 7 | `benchmarks/evm-sim` | not implemented |
| Kafka end-to-end | 6 | `benchmarks/kafka-e2e` | not implemented |
| Backtester replay | 8 | `benchmarks/backtester` | not implemented |
| k6 API load | 11 | `benchmarks/k6` | not implemented |
| Chaos | 11 | `make chaos` | not implemented |
