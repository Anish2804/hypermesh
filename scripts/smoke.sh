#!/usr/bin/env bash
# Phase 0 gate check: verifies every service of the requested profiles answers
# a real request (not just "container running"). Exit code != 0 on any failure.
#   scripts/smoke.sh            -> lite profile
#   scripts/smoke.sh lite data  -> lite + data
set -uo pipefail

profiles=("${@:-lite}")
fail=0
pass() { printf '  \033[32mPASS\033[0m %s\n' "$*"; }
bad()  { printf '  \033[31mFAIL\033[0m %s\n' "$*"; fail=1; }

rpc() { # url method
  curl -fsS -m 5 -H 'content-type: application/json' \
    -d "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"$2\",\"params\":[]}" "$1"
}

for p in "${profiles[@]}"; do
  echo "[smoke] profile: $p"
  case "$p" in
    lite|full)
      v=$(docker exec hm-timescaledb psql -U "${POSTGRES_USER:-hypermesh}" -d "${POSTGRES_DB:-hypermesh}" -tAc \
          "select extversion from pg_extension where extname='timescaledb'" 2>/dev/null)
      [[ -n "$v" ]] && pass "timescaledb extension $v" || bad "timescaledb not answering"
      [[ "$(docker exec hm-redis redis-cli ping 2>/dev/null)" == "PONG" ]] && pass "redis PONG" || bad "redis not answering"
      cid=$(rpc "http://127.0.0.1:${HM_ANVIL_PORT:-18545}" eth_chainId 2>/dev/null | sed -n 's/.*"result":"\([^"]*\)".*/\1/p')
      [[ "$cid" == "0x7a69" ]] && pass "anvil chainId $cid (31337)" || bad "anvil eth_chainId -> '${cid}'"
      ;;&
    data|full)
      if docker exec hm-kafka /opt/kafka/bin/kafka-broker-api-versions.sh --bootstrap-server localhost:19092 >/dev/null 2>&1; then
        pass "kafka broker answering (KRaft)"
      else bad "kafka not answering"; fi
      curl -fsS -m 5 "http://127.0.0.1:${HM_REGISTRY_PORT:-18085}/subjects" >/dev/null 2>&1 &&
        pass "schema registry answering" || bad "schema registry not answering"
      ;;&
    sui|full)
      r=$(rpc "http://127.0.0.1:${HM_SUI_RPC_PORT:-19000}" sui_getChainIdentifier 2>/dev/null)
      [[ "$r" == *result* ]] && pass "sui localnet $r" || bad "sui rpc not answering"
      ;;
    svm)
      r=$(rpc "http://127.0.0.1:${HM_SOLANA_RPC_PORT:-18899}" getHealth 2>/dev/null)
      [[ "$r" == *ok* ]] && pass "solana-test-validator healthy" || bad "solana rpc not answering"
      ;;
    lite|data) ;;
    *) bad "unknown profile $p" ;;
  esac
done
exit $fail
