// hm-backtest: see docs/specs/backtester.md. Usage:
//   hm-backtest run [--set NAME=VALUE]... LOG...            one run, prints the fills' hash and the
//   profit hm-backtest fills [--set NAME=VALUE]... LOG...          the same with every fill, for
//   cross-checks hm-backtest walk-forward [--threads N] OUT.json LOG...  7 days of training, 2 days
//   of test, repeated
#include <algorithm>
#include <chrono>
#include <cinttypes>
#include <cstdio>
#include <exception>
#include <map>
#include <memory>
#include <stdexcept>
#include <string>
#include <string_view>
#include <thread>
#include <vector>

#include "hm/bt/walk_forward.hpp"

namespace {

using namespace hm::bt;

constexpr std::int64_t kDay = 86'400 * kSecond;

void set(Settings& s, std::string_view text) {
  const std::map<std::string_view, std::int64_t Settings::*> names{
      {"entry", &Settings::entry},
      {"exit", &Settings::exit},
      {"size", &Settings::size},
      {"block_delay", &Settings::block_delay},
      {"cex_latency", &Settings::cex_latency},
      {"cex_fee", &Settings::cex_fee},
      {"pool_fee", &Settings::pool_fee},
      {"slippage", &Settings::slippage},
      {"max_book_slippage", &Settings::max_book_slippage},
      {"tolerance", &Settings::tolerance},
      {"gas_units", &Settings::gas_units},
      {"priority_fee", &Settings::priority_fee},
      {"max_position", &Settings::max_position},
      {"max_loss", &Settings::max_loss},
      {"max_reverts", &Settings::max_reverts},
  };
  const auto split = text.find('=');
  const auto name = names.find(text.substr(0, split));
  if (split == std::string_view::npos || name == names.end()) {
    throw std::invalid_argument("unknown setting: " + std::string(text));
  }
  s.*name->second = std::stoll(std::string(text.substr(split + 1)));
}

void print(std::FILE* out, const char* name, const Stats& s) {
  std::fprintf(
      out,
      "\"%s\": {\"profitUsdc\": %.2f, \"sharpe\": %.3f, \"sortino\": %.3f, \"calmar\": %.3f, "
      "\"maxDrawdownUsdc\": %.2f, \"drawdownHours\": %" PRId64
      ", \"hitRate\": %.4f, \"profitFactor\": %.3f, "
      "\"turnover\": %.3f, \"exposure\": %.4f, \"var99\": %.7f, \"cvar99\": %.7f, \"trades\": "
      "%" PRId64 ", \"reverts\": %" PRId64 ", \"hours\": %" PRId64 "}",
      name, s.profit, s.sharpe, s.sortino, s.calmar, s.max_drawdown, s.drawdown_hours, s.hit_rate,
      s.profit_factor, s.turnover, s.exposure, s.var99, s.cvar99, s.trades, s.reverts, s.hours);
}

void write(const std::string& path, std::span<const Event> events, const Report& r,
           const Settings& base, std::int64_t capital) {
  const std::unique_ptr<std::FILE, int (*)(std::FILE*)> file(std::fopen(path.c_str(), "w"),
                                                             std::fclose);
  if (!file) throw std::runtime_error("can't write " + path);
  std::FILE* out = file.get();
  std::fprintf(out,
               "{\n\"label\": \"BACKTEST. Not a promise of returns.\",\n\"events\": "
               "%zu,\n\"hash\": \"%016" PRIx64 "\",\n",
               events.size(), r.hash);
  std::fprintf(out, "\"capitalUsdc\": %.2f,\n\"settingsTried\": %zu,\n", usdc(capital),
               r.tried.size());
  const Stats oos = statistics(r.out_of_sample, capital, base.max_position);
  print(out, "outOfSample", oos);
  std::fprintf(out, ",\n\"deflatedSharpeProbability\": %.4f,\n", deflated_sharpe(oos, r.trials));
  std::fprintf(out,
               "\"attributionUsdc\": {\"gap\": %.2f, \"poolFee\": %.2f, \"cexFee\": %.2f, \"gas\": "
               "%.2f, \"closing\": "
               "%.2f, \"impactSlippageAndMovement\": %.2f},\n",
               usdc(r.parts.gap), usdc(r.parts.pool_fee), usdc(r.parts.cex_fee), usdc(r.parts.gas),
               usdc(r.parts.closing), usdc(r.parts.movement));

  std::fprintf(out, "\"costs\": {");
  const auto costs = [&](const char* name, const auto& change) {
    print(out, name, with_costs(events, r, capital, change));
  };
  costs("asAssumed", [](Settings&) {});
  std::fprintf(out, ",\n");
  costs("feesTimes2", [](Settings& s) { s.cex_fee *= 2, s.pool_fee *= 2; });
  std::fprintf(out, ",\n");
  costs("slippageTimes2", [](Settings& s) { s.slippage *= 2; });
  std::fprintf(out, ",\n");
  // Both delays have to fit into a slot.
  costs("latencyTimes2", [](Settings& s) {
    s.cex_latency *= 2, s.block_delay = std::min(s.block_delay * 2, 11 * kSecond);
  });
  std::fprintf(out, ",\n");
  costs("gasTimes2", [](Settings& s) { s.gas_units *= 2; });
  std::fprintf(out, "},\n\"folds\": [\n");
  for (std::size_t i = 0; i < r.folds.size(); ++i) {
    const Fold& f = r.folds[i];
    std::fprintf(out,
                 "%s{\"trainStart\": %" PRId64 ", \"testStart\": %" PRId64 ", \"testEnd\": %" PRId64
                 ", \"chosen\": ",
                 i == 0 ? "" : ",\n", f.train.start / kSecond, f.test.start / kSecond,
                 f.test.end / kSecond);
    if (f.chosen) {
      const Settings& s = r.tried[*f.chosen];
      std::fprintf(
          out, "{\"entryPpm\": %" PRId64 ", \"exitPpm\": %" PRId64 ", \"sizeEth\": %" PRId64 "}",
          s.entry, s.exit, s.size / kUnit);
    } else {
      std::fprintf(out, "null");
    }
    std::fprintf(out, ",\n  ");
    print(out, "inSample", f.in_sample);
    std::fprintf(out, ",\n  ");
    print(out, "outOfSample", f.out_of_sample);
    std::fprintf(out, "}");
  }
  std::fprintf(out, "],\n\"equityCurve\": [");
  for (std::size_t i = 0; i < r.curve.size(); ++i) {
    std::fprintf(out, "%s[%" PRId64 ",%.2f]", i == 0 ? "" : ",", r.curve[i].ts / kSecond,
                 usdc(r.curve[i].equity));
  }
  std::fprintf(out, "]\n}\n");
  if (std::fflush(out) != 0) throw std::runtime_error("can't write " + path);
}

int main_(std::vector<std::string> args) {
  if (args.empty()) throw std::invalid_argument("usage: hm-backtest run|fills|walk-forward ...");
  const std::string& command = args[0];
  Settings settings;
  unsigned threads = std::thread::hardware_concurrency();
  std::vector<std::string> paths;
  for (std::size_t i = 1; i < args.size(); ++i) {
    if (args[i] == "--set" && i + 1 < args.size()) {
      set(settings, args[++i]);
    } else if (args[i] == "--threads" && i + 1 < args.size()) {
      threads = static_cast<unsigned>(std::stoul(args[++i]));
    } else {
      paths.push_back(args[i]);
    }
  }
  std::string out;
  if (command == "walk-forward" && !paths.empty()) {
    out = paths.front();
    paths.erase(paths.begin());
  }
  std::vector<Event> events;
  for (const std::string& path : paths) read_log(path, events);
  if (events.empty()) throw std::invalid_argument("no events");

  if (command == "walk-forward") {
    const std::int64_t start = events.front().ts / kDay * kDay;
    const Window all{start, (events.back().ts / kDay + 1) * kDay};
    // Enough to hold the largest position in ETH and in USDC on both venues.
    std::int64_t price = 0;
    for (const Event& e : events) {
      if (e.kind == Kind::trade) {
        price = e.price;
        break;
      }
    }
    const std::int64_t capital = 4 * value(price, settings.max_position);
    const auto begun = std::chrono::steady_clock::now();
    const Report report =
        walk_forward(events, settings, folds(all, 7 * kDay, 2 * kDay), capital, threads);
    const std::chrono::duration<double> took = std::chrono::steady_clock::now() - begun;
    write(out, events, report, settings, capital);
    std::printf("%016" PRIx64 "\n", report.hash);
    std::fprintf(stderr, "%zu folds in %.1f s on %u threads\n", report.folds.size(), took.count(),
                 threads);
    return 0;
  }
  if (command != "run" && command != "fills" && command != "stats")
    throw std::invalid_argument("unknown command " + command);
  const Result r = run(events, settings, events.front().ts, events.back().ts + 1);
  if (command == "stats") {
    const Stats x = statistics(track(r), 100'000 * kUnit, settings.max_position);
    for (const double v :
         {x.profit, x.sharpe, x.sortino, x.calmar, x.max_drawdown, x.hit_rate, x.profit_factor,
          x.turnover, x.exposure, x.var99, x.cvar99, x.skew, x.kurtosis}) {
      std::printf("%.17g\n", v);
    }
    return 0;
  }
  if (command == "fills") {
    for (const Fill& f : r.fills) {
      std::printf("%" PRId64 " %d %d %" PRId64 " %" PRId64 " %" PRId64 " %" PRId64 "\n", f.ts,
                  static_cast<int>(f.kind), f.dir, f.price, f.qty, f.cost, f.cash);
    }
  }
  std::printf("%016" PRIx64 " profit %" PRId64 " fills %zu samples %zu halt %d\n", r.hash, r.profit,
              r.fills.size(), r.samples.size(), static_cast<int>(r.halt));
  return 0;
}

}  // namespace

int main(int argc, char** argv) {
  try {
    return main_({argv + 1, argv + argc});
  } catch (const std::exception& error) {
    std::fprintf(stderr, "error: %s\n", error.what());
    return 1;
  }
}
