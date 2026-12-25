#include <gtest/gtest.h>

#include <algorithm>

#include "hm/bt/walk_forward.hpp"
#include "market.hpp"

namespace hm::bt {
namespace {

using namespace test;

Result replay(const std::vector<Event>& events, const Settings& s) {
  return run(events, s, events.front().ts, events.back().ts + 1);
}

// Round numbers: no fees, gas or impact unless a test sets them.
Settings plain() {
  Settings s;
  s.size = kUnit;
  s.cex_fee = s.pool_fee = s.slippage = s.gas_units = 0;
  s.max_position = kUnit;
  return s;
}

// The pool is 1% above Binance for one trade.
std::vector<Event> one_gap(std::int64_t after) {
  const std::int64_t big = 1'000'000 * kUnit;
  return {gas(kStart, 0), pool(kStart, usd(1'010), big), trade(kStart + kSecond, usd(1'000)),
          pool(kStart + kSlot, after, big), trade(kStart + 6 * kSlot, usd(1'000))};
}

TEST(Engine, TradesAGapAndHedges) {
  Settings s = plain();
  s.exit = 1'000'000;  // Never closes on its own.
  const Result r = replay(one_gap(usd(1'010)), s);
  ASSERT_EQ(r.fills.size(), 3U);
  EXPECT_EQ(r.fills[0].kind, FillKind::pool);
  EXPECT_EQ(r.fills[0].ts, kStart + kSlot + s.block_delay);
  EXPECT_EQ(r.fills[0].price, usd(1'010));
  EXPECT_EQ(r.fills[1].kind, FillKind::cex);
  EXPECT_EQ(r.fills[1].ts, r.fills[0].ts + s.cex_latency);
  EXPECT_EQ(r.fills[1].cash, usd(10));
  EXPECT_EQ(r.fills[2].kind, FillKind::close);
  EXPECT_EQ(r.profit, usd(10));
  EXPECT_EQ(r.trades, std::vector{usd(10)});
}

TEST(Engine, ChargesEveryCost) {
  Settings s = plain();
  s.exit = 1'000'000;
  s.cex_fee = 1'000;
  s.pool_fee = 500;
  s.slippage = 100;
  s.gas_units = 100'000;
  s.priority_fee = 10'000'000'000;  // 0.001 ETH = 1 USDC per transaction
  const Result r = replay(one_gap(usd(1'010)), s);
  // Pool: 1010 - 0.505 fee - 1 gas. Binance: 1000.1 + 1.0001 fee. Closing: 1000 * 0.0016 + 1 gas.
  EXPECT_EQ(r.fills[0].cash, usd(1'010) - 50'500'000 - usd(1));
  EXPECT_EQ(r.fills[1].cash, r.fills[0].cash - 100'010'000'000 - 100'010'000);
  EXPECT_EQ(r.profit, r.fills[1].cash - 160'000'000 - usd(1));
  EXPECT_EQ(r.parts.gap, usd(10));
  EXPECT_EQ(r.parts.gas, -usd(1));
  EXPECT_EQ(r.parts.pool_fee, -50'500'000);
  EXPECT_EQ(r.parts.cex_fee, -100'010'000);
  EXPECT_EQ(r.parts.closing, -160'000'000 - usd(1));
  EXPECT_EQ(r.parts.movement, -10'000'000);  // Slippage on Binance
}

TEST(Engine, GetsTheWorsePriceOfTheBlock) {
  Settings s = plain();
  s.exit = 1'000'000;
  s.tolerance = 2'000;
  EXPECT_EQ(replay(one_gap(usd(1'020)), s).fills[0].price, usd(1'010));
  EXPECT_EQ(replay(one_gap(usd(1'009)), s).fills[0].price, usd(1'009));
}

TEST(Engine, RevertsBelowTheLimitAndPaysGas) {
  Settings s = plain();
  s.gas_units = 100'000;
  s.priority_fee = 10'000'000'000;
  const Result r = replay(one_gap(usd(1'000)), s);
  ASSERT_EQ(r.fills.size(), 1U);
  EXPECT_EQ(r.fills[0].kind, FillKind::revert);
  EXPECT_EQ(r.profit, -usd(1));
  EXPECT_TRUE(r.trades.empty());
}

TEST(Engine, ClosesAPositionWhenThePriceComesBack) {
  auto events = one_gap(usd(1'010));
  events.insert(events.end() - 1, {pool(kStart + 2 * kSlot, usd(995), 1'000'000 * kUnit),
                                   pool(kStart + 4 * kSlot, usd(1'000), 1'000'000 * kUnit)});
  Settings s = plain();
  s.entry = 1'000;
  const Result r = replay(events, s);
  ASSERT_EQ(r.fills.size(), 4U);
  EXPECT_EQ(r.fills[2].kind, FillKind::pool);
  EXPECT_EQ(r.fills[2].dir, -1);
  EXPECT_EQ(r.profit, usd(15));
}

TEST(Engine, HedgesFromTheBookInParts) {
  Settings s = plain();
  s.exit = 1'000'000;
  auto events = one_gap(usd(1'010));
  const std::int64_t half = kUnit / 2;
  events.insert(events.begin() + 3, {level(kStart + 2 * kSecond, 0, usd(999), kUnit),
                                     level(kStart + 2 * kSecond, 1, usd(1'001), half),
                                     level(kStart + 2 * kSecond, 1, usd(1'002), 0),
                                     level(kStart + 2 * kSecond, 1, usd(1'100), kUnit)});
  // The level at 1100 is beyond the limit of 0.2%, so half waits for the next slot.
  events.insert(events.end() - 1, level(kStart + kSlot + 5 * kSecond, 1, usd(1'002), kUnit));
  const Result r = replay(events, s);
  ASSERT_EQ(r.fills.size(), 4U);
  EXPECT_EQ(r.fills[1].qty, half);
  EXPECT_EQ(r.fills[1].price, usd(1'001));
  EXPECT_EQ(r.fills[2].ts, r.fills[1].ts + kSlot);
  EXPECT_EQ(r.fills[2].qty, half);
  EXPECT_EQ(r.trades.size(), 1U);
}

TEST(Engine, StopsForGoodAtEachLimit) {
  const auto events = random_market(1, 2'000);
  Settings s = busy();
  s.cex_fee = 3'000;
  s.entry = s.exit = -10'000;  // Loses with every trade.
  s.max_loss = usd(300);
  Result r = replay(events, s);
  EXPECT_EQ(r.halt, Halt::loss);
  // It stops at the first decision after the loss, so by at most one trade more, and closes.
  EXPECT_LT(r.profit, -usd(300));
  EXPECT_GT(r.profit, -usd(500));
  EXPECT_LT(r.fills.back().ts - r.fills.front().ts, 2'000 * kSlot);

  s = busy();
  s.tolerance = 0;
  s.max_reverts = 3;
  r = replay(events, s);
  EXPECT_EQ(r.halt, Halt::reverts);
  ASSERT_GE(r.fills.size(), 3U);
  int in_a_row = 0;
  for (const Fill& f : r.fills) {
    EXPECT_LT(in_a_row, 3) << "traded after the limit";
    if (f.kind == FillKind::revert) ++in_a_row;
    if (f.kind == FillKind::pool) in_a_row = 0;
    if (in_a_row == 3) break;
  }
  EXPECT_EQ(in_a_row, 3);
}

TEST(Engine, KeepsThePositionLimitAndTheMoneyAddsUp) {
  Settings s = busy();
  s.max_position = 4 * kUnit;
  const Result r = replay(random_market(2, 5'000), s);
  ASSERT_GT(r.trades.size(), 300U);
  std::int64_t position = 0, cash = 0, eth = 0;
  for (const Fill& f : r.fills) {
    if (f.kind == FillKind::pool) {
      position += f.dir * f.qty;
      eth -= f.dir * f.qty;
      cash += f.dir * value(f.price, f.qty) - f.cost;
    } else if (f.kind == FillKind::cex) {
      eth += f.dir * f.qty;
      cash -= f.dir * value(f.price, f.qty) + f.cost;
    } else {
      cash -= f.cost;
    }
    EXPECT_LE(std::abs(position), s.max_position);
    EXPECT_EQ(cash, f.cash);
  }
  EXPECT_EQ(eth, 0);
  EXPECT_EQ(r.profit, cash);
  const auto& p = r.parts;
  EXPECT_EQ(p.gap + p.pool_fee + p.cex_fee + p.gas + p.closing + p.movement, r.profit);
}

TEST(Engine, RefusesImpossibleSettings) {
  for (const auto& change : std::vector<void (*)(Settings&)>{
           [](Settings& s) { s.size = 0; }, [](Settings& s) { s.cex_latency = 0; },
           [](Settings& s) { s.block_delay = s.cex_latency; },
           [](Settings& s) { s.block_delay = 12 * kSecond; }}) {
    Settings s;
    change(s);
    EXPECT_THROW(Engine(s, 0, 1), std::invalid_argument);
  }
}

TEST(Determinism, SameHashEveryTimeAndOnAnyNumberOfThreads) {
  const auto events = random_market(3, 3'000);
  const Result first = replay(events, busy());
  ASSERT_GT(first.fills.size(), 300U);
  for (int i = 0; i < 10; ++i) EXPECT_EQ(replay(events, busy()).hash, first.hash);
  const Window all{events.front().ts, events.back().ts + 1};
  const auto plan = folds(all, 1'000 * kSlot, 500 * kSlot);
  ASSERT_EQ(plan.size(), 3U);  // The rest is shorter than a test window.
  const auto once = walk_forward(events, busy(), plan, usd(80'000), 1);
  for (const unsigned threads : {2U, 5U}) {
    EXPECT_EQ(walk_forward(events, busy(), plan, usd(80'000), threads).hash, once.hash);
  }
  auto other = events;
  for (Event& e : other) {
    if (e.kind == Kind::pool) e.price += 1;
  }
  EXPECT_NE(replay(other, busy()).hash, first.hash);
}

// Whatever happens after a moment must not change what was done before it.
TEST(NoLookAhead, TheFutureChangesNothingInThePast) {
  const auto events = random_market(4, 1'500);
  const std::int64_t end = events.back().ts + 1;
  const Result whole = run(events, busy(), events.front().ts, end);
  std::mt19937_64 random(5);
  std::size_t compared = 0;
  for (int i = 0; i < 100; ++i) {
    const std::size_t cut = random() % events.size();
    const std::int64_t moment = events[cut].ts;
    auto withheld =
        std::vector<Event>(events.begin(), events.begin() + static_cast<std::ptrdiff_t>(cut));
    auto shuffled = events;
    std::vector<std::int64_t> prices;
    for (std::size_t j = cut; j < events.size(); ++j) prices.push_back(events[j].price);
    std::shuffle(prices.begin(), prices.end(), random);
    for (std::size_t j = cut; j < events.size(); ++j) shuffled[j].price = prices[j - cut];
    for (const auto& changed : {withheld, shuffled}) {
      const Result r = run(changed, busy(), events.front().ts, end);
      for (std::size_t f = 0; f < whole.fills.size() && whole.fills[f].ts <= moment; ++f) {
        ASSERT_LT(f, r.fills.size());
        ASSERT_EQ(r.fills[f].ts, whole.fills[f].ts);
        ASSERT_EQ(r.fills[f].cash, whole.fills[f].cash);
        ++compared;
      }
    }
  }
  EXPECT_GT(compared, 10'000U);
}

// An order is fixed when it is sent: later prices only decide how it fills.
TEST(NoLookAhead, OrdersDependOnlyOnWhatWasVisible) {
  auto events = one_gap(usd(1'010));
  Settings s = plain();
  s.entry = 1'000;
  // A trade within the latency before the decision isn't visible yet, and would have hidden the
  // gap.
  events.insert(events.begin() + 3, trade(kStart + s.block_delay - s.cex_latency, usd(1'010)));
  EXPECT_FALSE(replay(events, s).fills.empty());
  events[3].ts -= 1;
  EXPECT_TRUE(replay(events, s).fills.empty());
}

TEST(NoLookAhead, TestDaysDontInfluenceTheChoice) {
  const auto events = random_market(6, 1'600);
  const Window all{events.front().ts, events.back().ts + 1};
  const auto plan = folds(all, 1'000 * kSlot, 500 * kSlot);
  ASSERT_EQ(plan.size(), 1U);
  auto changed = events;
  for (Event& e : changed) {
    if (e.ts >= plan[0].test.start && e.kind == Kind::pool) e.price = e.price * 11 / 10;
  }
  const auto a = walk_forward(events, busy(), plan, usd(80'000), 2);
  const auto b = walk_forward(changed, busy(), plan, usd(80'000), 2);
  ASSERT_TRUE(a.folds[0].chosen);
  EXPECT_EQ(a.folds[0].chosen, b.folds[0].chosen);
  EXPECT_EQ(a.folds[0].in_sample.profit, b.folds[0].in_sample.profit);
  EXPECT_NE(a.hash, b.hash);
}

}  // namespace
}  // namespace hm::bt
