#!/usr/bin/env bash
# Testnet deployment and latency run: Sepolia, Solana devnet, Sui testnet. Never mainnet.
# Usage: scripts/testnet.sh balances|deploy|run [hm-testnet run options]
# Throwaway keys: ~/.config/hypermesh/testnet (evm.env, solana.json, <sui address>.key).
set -euo pipefail
cd "$(dirname "$0")/.."
keys="${HM_TESTNET_KEYS:-$HOME/.config/hypermesh/testnet}"
program="$HOME/.config/hypermesh/solana-keys/intent_filler-keypair.json"
solana_rpc="${SOLANA_DEVNET_RPC_URL:-https://api.devnet.solana.com}"
evm_rpc="${SEPOLIA_RPC_URL:-https://ethereum-sepolia-rpc.publicnode.com}"
# Genesis hash of devnet: `solana genesis-hash --url devnet`, https://docs.solana.com/clusters
devnet_genesis=EtWTRABZaYq6iMfeYKouRu166VU2xqa1wcaWoxPkrZBG
set -a
# shellcheck disable=SC1091
source "$keys/evm.env"
set +a
sui_key=("$keys"/0x*.key)
tool=(target/debug/hm-testnet --solana-key "$keys/solana.json" --sui-key "${sui_key[0]}")

case "${1:-}" in
  balances)
    while read -r role address; do
      case "$role" in
        SOLANA) echo "$role $address $(solana balance "$address" --url "$solana_rpc")" ;;
        SUI) echo "$role $address $(sui client --client.env testnet gas "$address" --json | sed -n 's/.*"addressSuiBalance": "\(.*\)".*/\1/p') SUI" ;;
        *) echo "$role $address $(cast balance --ether "$address" --rpc-url "$evm_rpc") ETH" ;;
      esac
    done <"$keys/addresses"
    ;;
  deploy)
    [[ "$(solana genesis-hash --url "$solana_rpc")" == "$devnet_genesis" ]] || { echo "not Solana devnet" >&2; exit 1; }
    id="$(solana-keygen pubkey "$program")"
    solana program show "$id" --url "$solana_rpc" >/dev/null 2>&1 ||
      solana program deploy contracts/solana/target/deploy/intent_filler.so --program-id "$program" \
        --keypair "$keys/solana.json" --url "$solana_rpc"
    RUST_LOG=hm_testnet=info "${tool[@]}" deploy --solana-program "$id"
    ;;
  run)
    shift
    mkdir -p .local/testnet
    RUST_LOG="${RUST_LOG:-warn,hm_testnet=info}" "${tool[@]}" run "$@" | tee .local/testnet/report.json
    ;;
  *) sed -n 2,4p "$0"; exit 2 ;;
esac
