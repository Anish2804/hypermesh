#!/usr/bin/env bash
# Pipeline run on a local chain with reorgs, crashes and bad messages, audited against the chain
# (pipeline/e2e). Usage: scripts/pipeline.sh [hm-pipeline-e2e options]
# Needs `make up-pipeline`, `forge build --root contracts/evm`, and the binaries of the profile
# in HM_PROFILE (debug by default, release for load numbers).
set -euo pipefail
cd "$(dirname "$0")/.."
./scripts/preflight.sh "pipeline run"
[[ -f .env ]] && { set -a; . ./.env; set +a; }

profile="${HM_PROFILE:-debug}"
logs="$PWD/.local/pipeline"
mkdir -p "$logs"
rm -f "$logs"/*.log
export DATABASE_URL="postgres://${POSTGRES_USER:-hypermesh}:${POSTGRES_PASSWORD:-hypermesh_dev_only}@127.0.0.1:${HM_PG_PORT:-18432}/${POSTGRES_DB:-hypermesh}"
export REDIS_URL="redis://127.0.0.1:${HM_REDIS_PORT:-18379}"

# Not 18545: the run rewinds the chain, so it must never reach an Anvil someone else uses.
if (exec 3<>/dev/tcp/127.0.0.1/18546) 2>/dev/null; then echo "port 18546 is in use" >&2; exit 1; fi
anvil --port 18546 --silent >"$logs/anvil.log" 2>&1 &
anvil=$!
trap 'kill "$anvil" 2>/dev/null || true' EXIT
for _ in $(seq 100); do
  cast chain-id --rpc-url http://127.0.0.1:18546 >/dev/null 2>&1 && break
  sleep 0.1
done

RUST_LOG="${RUST_LOG:-info,sqlx=warn}" "target/$profile/hm-pipeline-e2e" \
  --evm-rpc http://127.0.0.1:18546 --binaries "target/$profile" --logs "$logs" "$@" |
  tee "$logs/report.json"
