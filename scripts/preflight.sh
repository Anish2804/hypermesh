#!/usr/bin/env bash
# Guard for heavy commands on the shared 8 GB dev laptop (docs/ENVIRONMENT.md).
# Refuses to continue when available memory or disk is below the threshold.
# Override with HM_SKIP_PREFLIGHT=1 (CI and the benchmark machine set this).
set -euo pipefail

[[ "${HM_SKIP_PREFLIGHT:-0}" == "1" ]] && exit 0

MIN_MEM_MB="${HM_MIN_MEM_MB:-1536}"
MIN_DISK_GB="${HM_MIN_DISK_GB:-10}"
what="${1:-heavy command}"

avail_mb=$(awk '/MemAvailable/ {print int($2/1024)}' /proc/meminfo)
avail_disk_gb=$(df -Pk . | awk 'NR==2 {print int($4/1024/1024)}')

printf '[preflight] %s: %s MB RAM available (min %s), %s GB disk free (min %s)\n' \
  "$what" "$avail_mb" "$MIN_MEM_MB" "$avail_disk_gb" "$MIN_DISK_GB"

if (( avail_mb < MIN_MEM_MB )); then
  echo "[preflight] REFUSING: not enough free memory. Stop other heavy work first." >&2
  exit 1
fi
if (( avail_disk_gb < MIN_DISK_GB )); then
  echo "[preflight] REFUSING: low disk. Prune build artifacts (make clean) first." >&2
  exit 1
fi
