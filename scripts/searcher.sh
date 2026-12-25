#!/usr/bin/env bash
# Runs the searcher on recorded mainnet state in a local Anvil, with reorgs, and compares its trades
# in TimescaleDB with the chain (crates/hm-searcher). SIMULATED: nothing here can reach mainnet.
# Usage: scripts/searcher.sh [hm-searcher-fork options]
# Needs `make up-pipeline`, `forge build --root contracts/evm`, and the binaries of the profile
# in HM_PROFILE (debug by default). scripts/record-searcher.py makes the recording.
set -euo pipefail
cd "$(dirname "$0")/.."
./scripts/preflight.sh "searcher run"
[[ -f .env ]] && { set -a; . ./.env; set +a; }

profile="${HM_PROFILE:-debug}"
genesis=crates/hm-searcher/fixtures/genesis-26564083.json
logs="$PWD/.local/searcher"
mkdir -p "$logs"
rm -f "$logs"/*.log
export DATABASE_URL="postgres://${POSTGRES_USER:-hypermesh}:${POSTGRES_PASSWORD:-hypermesh_dev_only}@127.0.0.1:${HM_PG_PORT:-18432}/${POSTGRES_DB:-hypermesh}"

# Not 18545: the run rewinds the chain, so it must never reach an Anvil someone else uses.
if (exec 3<>/dev/tcp/127.0.0.1/18546) 2>/dev/null; then echo "port 18546 is in use" >&2; exit 1; fi
field() { python3 -c 'import json,sys; print(int(json.load(open(sys.argv[1]))[sys.argv[2]], 16))' "$genesis" "$1"; }
anvil --port 18546 --silent --init "$genesis" --chain-id 31337 --number "$(field number)" \
  --timestamp "$(field timestamp)" --block-base-fee-per-gas "$(field baseFeePerGas)" \
  --gas-limit "$(field gasLimit)" >"$logs/anvil.log" 2>&1 &
anvil=$!
trap 'kill "$anvil" 2>/dev/null || true' EXIT
for _ in $(seq 200); do
  cast chain-id --rpc-url http://127.0.0.1:18546 >/dev/null 2>&1 && break
  kill -0 "$anvil" 2>/dev/null || { cat "$logs/anvil.log" >&2; exit 1; }
  sleep 0.1
done

RUST_LOG="${RUST_LOG:-info,sqlx=warn,alloy_pubsub=warn}" "target/$profile/hm-searcher-fork" \
  --ws ws://127.0.0.1:18546 --binaries "target/$profile" --logs "$logs" "$@" |
  tee "$logs/report.json"
