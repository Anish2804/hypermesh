// Replay speed on recorded market data: HM_LOGS="a.hmev b.hmev" hm_backtester_bench
#include <benchmark/benchmark.h>

#include <cstdlib>
#include <sstream>

#include "hm/bt/walk_forward.hpp"

namespace {

using namespace hm::bt;

const std::vector<Event>& events() {
  static const std::vector<Event> loaded = [] {
    std::vector<Event> all;
    const char* logs = std::getenv("HM_LOGS");
    std::istringstream paths(logs == nullptr ? "" : logs);
    for (std::string path; paths >> path;) read_log(path, all);
    return all;
  }();
  return loaded;
}

// In memory, one thread, one setting.
void replay(benchmark::State& state) {
  if (events().empty()) return state.SkipWithError("set HM_LOGS");
  for (auto _ : state) {
    benchmark::DoNotOptimize(
        run(events(), Settings{}, events().front().ts, events().back().ts + 1).hash);
  }
  state.SetItemsProcessed(state.iterations() * static_cast<std::int64_t>(events().size()));
}
BENCHMARK(replay)->Unit(benchmark::kMillisecond);

// All settings of the sweep; items are events times settings.
void sweep(benchmark::State& state) {
  if (events().empty()) return state.SkipWithError("set HM_LOGS");
  const auto settings = grid(Settings{});
  for (auto _ : state) {
    benchmark::DoNotOptimize(
        parallel(settings.size(), static_cast<unsigned>(state.range(0)), [&](std::size_t i) {
          return run(events(), settings[i], events().front().ts, events().back().ts + 1).hash;
        }));
  }
  state.SetItemsProcessed(state.iterations() *
                          static_cast<std::int64_t>(events().size() * settings.size()));
}
BENCHMARK(sweep)->Arg(1)->Arg(2)->Arg(4)->Unit(benchmark::kMillisecond)->UseRealTime();

}  // namespace
