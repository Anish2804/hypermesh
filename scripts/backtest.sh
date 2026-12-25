#!/usr/bin/env bash
# Every check of Phase 8 on 21 days of real market data. BACKTEST and REPLAY only.
# Usage: scripts/backtest.sh [--accept]   --accept stores a new result as the expected one
# Needs `make up` for the database; downloads the trades on the first run (60 MB).
set -euo pipefail
cd "$(dirname "$0")/.."
./scripts/preflight.sh "backtest"
[[ -f .env ]] && { set -a; . ./.env; set +a; }
out=.local/market
mkdir -p "$out"
export PAPER_DATABASE_URL="postgres://${POSTGRES_USER:-hypermesh}:${POSTGRES_PASSWORD:-hypermesh_dev_only}@127.0.0.1:${HM_PG_PORT:-18432}/${POSTGRES_DB:-hypermesh}"

cmake -S cpp -B cpp/build-release -G Ninja -DCMAKE_BUILD_TYPE=Release >/dev/null
cmake --build cpp/build-release -j 2 >"$out/build.log" || { cat "$out/build.log"; exit 1; }
cargo build --locked --release -p hm-paper
backtest=$PWD/cpp/build-release/backtester/hm-backtest
paper=$PWD/target/release/hm-paper

python3 -I scripts/record-history.py build >"$out/build-data.log" || { cat "$out/build-data.log"; exit 1; }
tail -1 "$out/build-data.log"
logs=("$PWD/$out"/2026-*.hmev)

echo "== walk-forward, on 1 to 4 threads, 10 runs"
for i in $(seq 10); do "$backtest" walk-forward --threads $((i % 4 + 1)) "$out/report-$i.json" "${logs[@]}" 2>/dev/null; done >"$out/hashes"
for i in $(seq 2 10); do cmp "$out/report-1.json" "$out/report-$i.json"; done
[[ $(sort -u "$out/hashes" | wc -l) == 1 ]]
[[ "${1:-}" == --accept ]] && cp "$out/report-1.json" benchmarks/market/report.json
cmp "$out/report-1.json" benchmarks/market/report.json
echo "10 identical reports, same as benchmarks/market/report.json: $(head -1 "$out/hashes")"

echo "== C++ and Rust on all days"
compare() {
  "$backtest" fills "$@" "${logs[@]}" >"$out/cpp.txt"
  "$paper" replay --fills "$@" "${logs[@]}" >"$out/rust.txt" 2>"$out/rust.err" || { cat "$out/rust.err"; exit 1; }
  cmp "$out/cpp.txt" "$out/rust.txt"
  echo "same: $(tail -1 "$out/cpp.txt")"
}
compare --set entry=-3000 --set exit=-3000 --set size=500000000 --set max_reverts=1000000 --set max_loss=1000000000000000
compare --set entry=-2000 --set exit=-1500 --set max_reverts=1000000 --set block_delay=8000000000 --set cex_latency=2000000000

echo "== the paper engine stops at each limit"
compare | tee "$out/halt"
grep -q "halt 2$" "$out/halt"
compare --set entry=-3000 --set exit=-3000 --set max_loss=30000000000 | tee "$out/halt"
grep -q "halt 1$" "$out/halt"

echo "== C++ and Python"
checks=()
for day in 2026-12-03 2026-12-05 2026-12-20; do
  (cd ml && uv run -q --locked python -m reference.crosscheck "$backtest" "$OLDPWD/$out/$day.hmev") &
  checks+=($!)
done
for check in "${checks[@]}"; do wait "$check"; done
echo "all checks passed"
