#!/usr/bin/env bash
# Runs every benchmark suite that exists. Suites register themselves as
# benchmarks/<suite>/run.sh (added per phase; see docs/BENCHMARKS.md).
# Results go to benchmarks/results/<date>-<sha>/ together with machine info.
set -euo pipefail
cd "$(dirname "$0")"
shopt -s nullglob
suites=(*/run.sh)
if (( ${#suites[@]} == 0 )); then
  echo "No benchmark suites are implemented yet (Phase 0). Nothing was measured."
  exit 0
fi
out="results/$(date -u +%Y%m%dT%H%M%SZ)-$(git rev-parse --short HEAD)"
mkdir -p "$out"
{ uname -a; lscpu; cat /sys/devices/system/cpu/cpu0/cpufreq/scaling_governor 2>/dev/null || echo "governor: unavailable"; } > "$out/machine.txt"
for s in "${suites[@]}"; do
  name="${s%/run.sh}"
  echo "== $name"
  "./$s" "$out/$name"
done
echo "results in benchmarks/$out"
