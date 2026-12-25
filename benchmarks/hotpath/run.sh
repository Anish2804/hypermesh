#!/usr/bin/env bash
# Log-to-decision latency on recorded mainnet logs. Usage: run.sh OUTPUT_PREFIX (see ../run.sh)
set -euo pipefail
cd "$(dirname "$0")/../.."
[[ "$1" == /* ]] && out="$1" || out="benchmarks/$1"
cargo bench --locked -p hm-strategies --bench hot_path >"$out.json"
