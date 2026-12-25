#!/usr/bin/env bash
# Indexes the public testnet deployment (deployments/testnet.json) into the local stack, read-only and
# without keys, then compares it with the settled intents of the recorded testnet run.
# Usage: scripts/pipeline-testnet.sh [seconds to wait for the backfill, default 90]
# Needs `make up-pipeline` and `cargo build -p hm-indexer -p hm-consumers`.
set -euo pipefail
cd "$(dirname "$0")/.."
[[ -f .env ]] && { set -a; . ./.env; set +a; }
get() { python3 -c 'import json,sys; print(json.load(open("deployments/testnet.json"))[sys.argv[1]])' "$1"; }
logs=.local/pipeline-testnet
mkdir -p "$logs"
export DATABASE_URL="postgres://${POSTGRES_USER:-hypermesh}:${POSTGRES_PASSWORD:-hypermesh_dev_only}@127.0.0.1:${HM_PG_PORT:-18432}/${POSTGRES_DB:-hypermesh}"
export REDIS_URL="redis://127.0.0.1:${HM_REDIS_PORT:-18379}"
export NO_COLOR=1 RUST_LOG="${RUST_LOG:-info,sqlx=warn}"
bin=target/debug
pids=()
trap 'kill "${pids[@]}" 2>/dev/null || true; wait 2>/dev/null || true' EXIT
start() { local name="$1"; shift; "$@" 2>"$logs/$name.log" & pids+=($!); }

# First slot with a transaction of the program, and the checkpoint that published the package.
start evm $bin/hm-indexer --poll-ms 4000 evm --rpc "${SEPOLIA_RPC_URL:-https://ethereum-sepolia-rpc.publicnode.com}" \
  --escrow "$(get escrow)" --contracts "$(get registry),$(get verifier)" --start "$(get deployBlock)"
start solana $bin/hm-indexer --poll-ms 5000 solana --rpc "${SOLANA_DEVNET_RPC_URL:-https://api.devnet.solana.com}" \
  --program "$(get solanaProgram)" --domain 1002 --start 536698293
start sui $bin/hm-indexer --poll-ms 5000 sui --rpc "${SUI_TESTNET_RPC_URL:-https://fullnode.testnet.sui.io:443}" \
  --package "$(get suiPackage)" --domain 2002 --start 421670677
chains=evm-11155111,solana-1002,sui-2002
start timescale $bin/hm-sink --chains $chains timescale
start redis $bin/hm-sink --chains $chains redis

for _ in $(seq $((${1:-90} / 3))); do
  sleep 3
  python3 scripts/check-testnet-index.py >"$logs/report.json" && break
done
cat "$logs/report.json"
python3 scripts/check-testnet-index.py >/dev/null
