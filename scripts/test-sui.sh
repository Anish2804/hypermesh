#!/usr/bin/env bash
# Runs the Sui Move suites as independent groups in parallel (separate build directories).
# Usage: scripts/test-sui.sh [fuzz seeds per property, default 10]
set -uo pipefail
cd "$(dirname "$0")/../contracts/sui"
seeds="${1:-10}"
out="${XDG_CACHE_HOME:-$HOME/.cache}/hypermesh/sui-build"
# Every test module must match exactly one group; the count check below catches a missed one.
groups=(attestation_tests:: solver_registry_tests:: tick_bitmap_tests:: intent_filler_tests:: intent_escrow_ orderbook_tests::)
declared=$(grep -hoE '^#\[(test|random_test)\b' tests/*.move | wc -l)

run() {
  local name="${1%%::*}"
  mkdir -p "$out/$name"
  sui move test "$1" --install-dir "$out/$name" --threads 2 --rand-num-iters "$seeds" \
    --warnings-are-errors >"$out/$name.log" 2>&1
}
status=0
# Two at a time: each compiler uses a few hundred MB and the laptop is shared.
for ((i = 0; i < ${#groups[@]}; i += 2)); do
  pids=()
  for group in "${groups[@]:i:2}"; do run "$group" & pids+=($!); done
  for pid in "${pids[@]}"; do wait "$pid" || status=1; done
done
total=0
for group in "${groups[@]}"; do
  log="$out/${group%%::*}.log"
  summary=$(grep -a 'Test result' "$log") || { status=1; summary="no result"; }
  echo "$group $summary"
  grep -qa 'Test result: OK' "$log" || { status=1; grep -av 'PASS' "$log" | tail -60; }
  total=$((total + $(grep -ac '\[ PASS' "$log")))
done
echo "passed $total of $declared declared tests ($seeds seeds per property)"
[[ "$total" -eq "$declared" ]] || status=1
exit "$status"
