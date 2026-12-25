#include <gtest/gtest.h>

#include "hm/bt/walk_forward.hpp"
#include "market.hpp"

namespace hm::bt {
namespace {

using namespace test;

Track equity(std::vector<std::int64_t> values) {
  Track t;
  for (const std::int64_t v : values) {
    t.equity.push_back(usd(v));
    t.position.push_back(kUnit);
  }
  return t;
}

TEST(Stats, KnownValues) {
  // Hourly returns on 100: +1%, -2%, +3%, 0%.
  Track t = equity({1, -1, 2, 2});
  t.trades = {usd(3), -usd(1), usd(1)};
  const Stats s = statistics(t, usd(100), 2 * kUnit);
  EXPECT_DOUBLE_EQ(s.profit, 2);
  const double mean = 0.005, deviation = std::sqrt((0.005 * 0.005 * 2 + 0.025 * 0.025 * 2) / 3);
  EXPECT_NEAR(s.hourly_sharpe, mean / deviation, 1e-12);
  EXPECT_NEAR(s.sharpe, mean / deviation * std::sqrt(8'760), 1e-9);
  EXPECT_NEAR(s.sortino, mean / 0.01 * std::sqrt(8'760), 1e-9);
  EXPECT_DOUBLE_EQ(s.max_drawdown, 2);
  EXPECT_EQ(s.drawdown_hours, 1);
  EXPECT_NEAR(s.calmar, 0.5 * 8'760 / 2, 1e-9);
  EXPECT_NEAR(s.var99, 0.02, 1e-12);
  EXPECT_NEAR(s.cvar99, 0.02, 1e-12);
  EXPECT_NEAR(s.hit_rate, 2.0 / 3, 1e-12);
  EXPECT_DOUBLE_EQ(s.profit_factor, 4);
  EXPECT_DOUBLE_EQ(s.exposure, 0.5);
  EXPECT_NEAR(s.skew, 0, 1e-9);
}

TEST(Stats, NothingHappened) {
  const Stats s = statistics(equity({0, 0, 0}), usd(100), kUnit);
  EXPECT_EQ(s.sharpe, 0);
  EXPECT_EQ(s.max_drawdown, 0);
  EXPECT_EQ(s.profit_factor, 0);
  EXPECT_EQ(statistics(Track{}, usd(100), kUnit).hours, 0);
}

TEST(Stats, NormalDistribution) {
  EXPECT_NEAR(normal_quantile(0.975), 1.959963984540054, 1e-9);
  EXPECT_NEAR(normal_cdf(normal_quantile(0.2)), 0.2, 1e-12);
}

// The example of the paper: 100 trials, variance 1/2 per year, 1250 days, Sharpe 2.5 per year,
// skewness -3 and kurtosis 10 give 0.9004.
TEST(Stats, DeflatedSharpeRatioOfThePaper) {
  Stats s;
  s.hourly_sharpe = 2.5 / std::sqrt(250);
  s.skew = -3;
  s.kurtosis = 10;
  s.hours = 1'250;
  std::vector<double> trials;
  const double each = std::sqrt(0.5 / 250 * 99 / 100);
  for (int i = 0; i < 100; ++i) trials.push_back(i % 2 == 0 ? each : -each);
  EXPECT_NEAR(deflated_sharpe(s, trials), 0.9004, 0.0005);
  EXPECT_EQ(deflated_sharpe(s, std::vector<double>{1.0}), 0);
}

TEST(WalkForward, WindowsFollowEachOther) {
  const auto plan = folds({0, 21}, 7, 2);
  ASSERT_EQ(plan.size(), 7U);
  for (std::size_t i = 0; i < plan.size(); ++i) {
    EXPECT_EQ(plan[i].train.end, plan[i].test.start);
    EXPECT_EQ(plan[i].train.end - plan[i].train.start, 7);
    if (i > 0) {
      EXPECT_EQ(plan[i].test.start, plan[i - 1].test.end);
    }
  }
}

TEST(WalkForward, ChoosesTheBestThatMadeMoney) {
  std::vector<Stats> stats(3);
  EXPECT_FALSE(choose(stats));
  stats[0].profit = -1;
  stats[0].sharpe = 9;
  stats[1].profit = 5;
  stats[1].sharpe = 1;
  stats[2].profit = 1;
  stats[2].sharpe = 2;
  EXPECT_EQ(choose(stats), 2U);
}

TEST(WalkForward, StaysOutWhenEverythingLoses) {
  const auto events = random_market(8, 1'600);
  Settings expensive = busy();
  expensive.cex_fee = 10'000;
  expensive.gas_units = 100'000'000;
  const auto plan = folds({events.front().ts, events.back().ts + 1}, 1'000 * kSlot, 500 * kSlot);
  const auto r = walk_forward(events, expensive, plan, usd(80'000), 2);
  EXPECT_FALSE(r.folds[0].chosen);
  EXPECT_EQ(r.out_of_sample.equity.back(), 0);
  EXPECT_EQ(with_costs(events, r, usd(80'000), [](Settings&) {}).trades, 0);
}

TEST(WalkForward, UnchangedCostsGiveTheSameResult) {
  const auto events = random_market(9, 2'100);
  const auto plan = folds({events.front().ts, events.back().ts + 1}, 1'000 * kSlot, 500 * kSlot);
  const auto r = walk_forward(events, busy(), plan, usd(80'000), 3);
  ASSERT_TRUE(r.folds[0].chosen && r.folds[1].chosen);
  const Stats oos = statistics(r.out_of_sample, usd(80'000), busy().max_position);
  EXPECT_GT(oos.trades, 50);
  const Stats same = with_costs(events, r, usd(80'000), [](Settings&) {});
  EXPECT_DOUBLE_EQ(same.profit, oos.profit);
  EXPECT_DOUBLE_EQ(same.sharpe, oos.sharpe);
  EXPECT_LT(with_costs(events, r, usd(80'000), [](Settings& s) { s.cex_fee *= 2; }).profit,
            oos.profit);
}

}  // namespace
}  // namespace hm::bt
