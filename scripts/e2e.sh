#!/usr/bin/env bash
# End-to-end settlement run on local chains (crates/hm-e2e).
# Usage: scripts/e2e.sh solana|sui|all [hm-e2e options]
# Needs the contract artifacts: `forge build`, `make build-solana` and `sui move build`.
# On the laptop run one destination at a time; each chain needs up to 1 GB.
set -euo pipefail
cd "$(dirname "$0")/.."
target="${1:?usage: scripts/e2e.sh solana|sui|all [options]}"
shift
[[ "$target" =~ ^(solana|sui|all)$ ]] || { echo "unknown target: $target" >&2; exit 2; }
./scripts/preflight.sh "e2e $target"

run="$PWD/.local/e2e"
mkdir -p "$run"
work="$(mktemp -d "$run/run.XXXXXX")" # on disk: /tmp is a small tmpfs here
pids=()
cleanup() {
  for pid in "${pids[@]}"; do kill "$pid" 2>/dev/null || true; done
  wait 2>/dev/null || true
  rm -rf "$work"
}
trap cleanup EXIT

port_free() { ! (exec 3<>"/dev/tcp/127.0.0.1/$1") 2>/dev/null; }
# wait_for NAME PID COMMAND...
wait_for() {
  local name="$1" pid="$2"
  shift 2
  for _ in $(seq 240); do
    kill -0 "$pid" 2>/dev/null || { echo "$name exited" >&2; tail -20 "$run/$name.log" >&2; exit 1; }
    "$@" >/dev/null 2>&1 && return
    sleep 0.5
  done
  echo "$name did not become ready" >&2
  exit 1
}

# Not 18545: the run moves the chain's clock, so it must never reach an Anvil someone else uses.
port_free 18546 || { echo "port 18546 is in use" >&2; exit 1; }
# Genesis is in the past because the setup's instant blocks move the clock ahead of real time.
anvil --port 18546 --silent --timestamp "$(($(date +%s) - 600))" >"$run/anvil.log" 2>&1 &
pids+=($!)
wait_for anvil $! cast chain-id --rpc-url http://127.0.0.1:18546
options=(--evm-rpc http://127.0.0.1:18546)

if [[ "$target" != sui ]]; then
  port_free 18899 || { echo "port 18899 is in use (make svm-down?)" >&2; exit 1; }
  program="$(sed -n 's/^intent_filler = "\(.*\)"/\1/p' contracts/solana/Anchor.toml)"
  solana-test-validator --quiet --reset --ledger "$work/ledger" --rpc-port 18899 \
    --faucet-port 18990 --gossip-port 18001 --dynamic-port-range 18002-18030 \
    --bpf-program "$program" contracts/solana/target/deploy/intent_filler.so \
    >"$run/solana.log" 2>&1 &
  pids+=($!)
  wait_for solana $! solana cluster-version --url http://127.0.0.1:18899
  options+=(--solana-program "$program")
fi
if [[ "$target" != solana ]]; then
  port_free 19000 || { echo "port 19000 is in use (make down?)" >&2; exit 1; }
  TMPDIR="$work" RUST_LOG=warn sui start --force-regenesis --fullnode-rpc-port 19000 \
    --with-faucet=127.0.0.1:19123 >"$run/sui.log" 2>&1 &
  pids+=($!)
  wait_for sui $! curl -fsS http://127.0.0.1:19123/
  options+=(--sui-modules contracts/sui/build/hypermesh/bytecode_modules)
fi

RUST_LOG="${RUST_LOG:-hm_e2e=info}" target/debug/hm-e2e "${options[@]}" "$@" | tee "$run/report-$target.json"
