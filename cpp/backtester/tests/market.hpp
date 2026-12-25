#pragma once
// Made-up market data for tests. Nothing here is a real price.

#include <random>
#include <vector>

#include "hm/bt/engine.hpp"

namespace hm::bt::test {

inline constexpr std::int64_t kStart = 1'800'000'000 / 12 * kSlot + kSlotOffset;  // A slot
inline constexpr std::int64_t usd(std::int64_t x) { return x * kUnit; }

inline Event trade(std::int64_t ts, std::int64_t price) {
  return {ts, 0, price, kUnit, 0, Kind::trade, 0, 1, 1};
}
inline Event pool(std::int64_t ts, std::int64_t price, std::int64_t depth = 100 * kUnit) {
  return {ts, 0, price, depth, 0, Kind::pool, 0, 2, 1};
}
inline Event gas(std::int64_t ts, std::int64_t wei) {
  return {ts, 0, wei, 0, 0, Kind::gas, 0, 2, 1};
}
inline Event level(std::int64_t ts, std::uint8_t side, std::int64_t price, std::int64_t qty) {
  return {ts, 0, price, qty, 0, Kind::level, side, 1, 1};
}

// Two prices that wander and stay near each other.
inline std::vector<Event> random_market(std::uint64_t seed, int slots) {
  std::mt19937_64 random(seed);
  const auto step = [&](std::int64_t most) {
    return static_cast<std::int64_t>(random() % static_cast<std::uint64_t>(2 * most + 1)) - most;
  };
  std::vector<Event> events;
  std::int64_t cex = usd(2'000);
  for (int i = 0; i < slots; ++i) {
    const std::int64_t slot = kStart + i * kSlot;
    events.push_back(gas(slot, 1'000'000'000 + step(900'000'000)));
    events.push_back(pool(slot, cex + step(usd(12)), 50 * kUnit + step(20 * kUnit)));
    for (int t = 1; t < 12; ++t) {
      cex += step(usd(1));
      events.push_back(trade(slot + t * kSecond + step(400'000'000), cex));
    }
  }
  return events;
}

// Trades often: small costs, no halt.
inline Settings busy() {
  Settings s;
  s.entry = -500;
  s.exit = -500;
  s.cex_fee = 100;
  s.max_loss = 1'000'000'000 * kUnit;
  s.max_reverts = 1'000'000;
  return s;
}

}  // namespace hm::bt::test
