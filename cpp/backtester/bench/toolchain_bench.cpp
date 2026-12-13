// Toolchain smoke benchmark (proves Google Benchmark builds and runs).
// Not a published metric. Real replay-throughput benchmarks arrive in Phase 8.
#include <cstdint>
#include <numeric>
#include <vector>

#include <benchmark/benchmark.h>

static void BM_SumInt64(benchmark::State& state) {
  std::vector<std::int64_t> v(static_cast<std::size_t>(state.range(0)), 1);
  for (auto _ : state) {
    benchmark::DoNotOptimize(std::accumulate(v.begin(), v.end(), std::int64_t{0}));
  }
  state.SetItemsProcessed(state.iterations() * state.range(0));
}
BENCHMARK(BM_SumInt64)->Arg(1 << 12);
