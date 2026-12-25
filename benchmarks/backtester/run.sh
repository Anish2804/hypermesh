#!/usr/bin/env bash
# Replay speed of the C++ backtester. Usage: run.sh OUTPUT_PREFIX (see ../run.sh)
# Needs scripts/backtest.sh to have run once, for the data and the build.
set -euo pipefail
cd "$(dirname "$0")/../.."
[[ "$1" == /* ]] && out="$1" || out="benchmarks/$1"
HM_LOGS="$(echo .local/market/2026-*.hmev)" cpp/build-release/backtester/hm_backtester_bench \
  --benchmark_repetitions=5 --benchmark_out="$out.json" --benchmark_out_format=json
