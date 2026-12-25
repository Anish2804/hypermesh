#pragma once
// Parameter sweep on several threads, and walk-forward: choose on the past, measure on the days
// after.

#include <algorithm>
#include <atomic>
#include <cstdint>
#include <optional>
#include <span>
#include <thread>
#include <utility>
#include <vector>

#include "hm/bt/engine.hpp"
#include "hm/bt/stats.hpp"

namespace hm::bt {

struct Window {
  std::int64_t start;
  std::int64_t end;
};

// Runs every job; result i belongs to job i, whatever the number of threads.
template <typename Job>
auto parallel(std::size_t jobs, unsigned threads, const Job& job) {
  std::vector<decltype(job(std::size_t{}))> results(jobs);
  std::atomic<std::size_t> next{0};
  {
    std::vector<std::jthread> pool;
    for (unsigned t = 0; t < std::max(1U, threads); ++t) {
      pool.emplace_back([&] {
        for (std::size_t i = next++; i < jobs; i = next++) results[i] = job(i);
      });
    }
  }
  return results;
}

// All settings that are tried. Fixed before the first run on test days.
inline std::vector<Settings> grid(const Settings& base) {
  std::vector<Settings> all;
  for (const std::int64_t size : {1, 2, 5}) {
    for (const std::int64_t entry : {0, 200, 500, 1'000, 2'000}) {
      for (const std::int64_t exit : {-1'500, -1'000, -500, 0}) {
        Settings s = base;
        s.size = size * kUnit;
        s.entry = entry;
        s.exit = exit;
        all.push_back(s);
      }
    }
  }
  return all;
}

struct Fold {
  Window train;
  Window test;
  std::optional<std::size_t> chosen;  // Nothing, if every setting lost money in training
  Stats in_sample;
  Stats out_of_sample;
};

struct Report {
  std::vector<Settings> tried;
  std::vector<Fold> folds;
  Track out_of_sample;
  Track in_sample;
  std::vector<Sample> curve;  // Out of sample, summed up
  Attribution parts;
  std::vector<double> trials;  // Hourly Sharpe ratio of every setting on the test days
  std::uint64_t hash = 14'695'981'039'346'656'037U;
};

inline std::vector<Fold> folds(Window all, std::int64_t train, std::int64_t test) {
  std::vector<Fold> result;
  for (std::int64_t t = all.start + train; t + test <= all.end; t += test) {
    result.push_back({.train = {t - train, t},
                      .test = {t, t + test},
                      .chosen = {},
                      .in_sample = {},
                      .out_of_sample = {}});
  }
  return result;
}

inline Track track(const Result& run) {
  Track t;
  t.add(run);
  return t;
}

// The best Sharpe ratio in training among settings that made money there.
inline std::optional<std::size_t> choose(std::span<const Stats> stats) {
  std::optional<std::size_t> best;
  for (std::size_t i = 0; i < stats.size(); ++i) {
    if (stats[i].profit > 0 && (!best || stats[i].sharpe > stats[*best].sharpe)) best = i;
  }
  return best;
}

// A run that never trades.
inline Result idle(Window w) {
  Result r;
  for (std::int64_t t = w.start; t < w.end; t += kSampleSlots * kSlot)
    r.samples.push_back({t, 0, 0});
  return r;
}

inline Report walk_forward(std::span<const Event> events, const Settings& base,
                           std::vector<Fold> plan, std::int64_t capital, unsigned threads) {
  Report report;
  report.tried = grid(base);
  const std::size_t n = report.tried.size();
  std::vector<Track> trials(n);
  for (Fold& fold : plan) {
    const auto on = [&](Window w) {
      return parallel(n, threads, [&, w](std::size_t i) {
        return run(events, report.tried[i], w.start, w.end);
      });
    };
    const auto trained = on(fold.train);
    std::vector<Stats> stats;
    stats.reserve(n);
    for (const Result& r : trained)
      stats.push_back(statistics(track(r), capital, base.max_position));
    fold.chosen = choose(stats);
    // The choice is made. Now the test days, for all settings, because the deflated Sharpe ratio
    // needs to know how much they differ.
    const auto tested = on(fold.test);
    for (std::size_t i = 0; i < n; ++i) trials[i].add(tested[i]);

    const Result flat = idle(fold.test);
    const Result* test = &flat;
    if (const std::size_t best = fold.chosen.value_or(n); best < n) {
      test = &tested[best];
      fold.in_sample = stats[best];
      report.in_sample.add(trained[best]);
    }
    fold.out_of_sample = statistics(track(*test), capital, base.max_position);
    const std::int64_t before = report.out_of_sample.equity.back();
    for (const Sample& s : test->samples)
      report.curve.push_back({s.ts, before + s.equity, s.position});
    report.out_of_sample.add(*test);
    report.hash = (report.hash ^ test->hash) * 1'099'511'628'211U;
    report.parts.gap += test->parts.gap;
    report.parts.pool_fee += test->parts.pool_fee;
    report.parts.cex_fee += test->parts.cex_fee;
    report.parts.gas += test->parts.gas;
    report.parts.closing += test->parts.closing;
    report.parts.movement += test->parts.movement;
  }
  for (const Track& t : trials)
    report.trials.push_back(statistics(t, capital, base.max_position).hourly_sharpe);
  report.folds = std::move(plan);
  return report;
}

// The same choices with other costs. The settings aren't chosen again.
inline Stats with_costs(std::span<const Event> events, const Report& report, std::int64_t capital,
                        const auto& change) {
  Track track;
  for (const Fold& fold : report.folds) {
    if (!fold.chosen) {
      track.add(idle(fold.test));
      continue;
    }
    Settings s = report.tried[*fold.chosen];
    change(s);
    track.add(run(events, s, fold.test.start, fold.test.end));
  }
  return statistics(track, capital, report.tried.front().max_position);
}

}  // namespace hm::bt
