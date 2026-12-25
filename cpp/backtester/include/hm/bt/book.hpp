#pragma once
// Order book rebuilt from level updates, and what a taker's order gets from it.

#include <algorithm>
#include <array>
#include <cstdint>
#include <limits>
#include <vector>

#include "hm/bt/money.hpp"

namespace hm::bt {

struct Taken {
  std::int64_t qty = 0;
  std::int64_t value = 0;
};

class Book {
 public:
  void reset() {
    sides_[0].clear();
    sides_[1].clear();
  }

  // Sets the amount at a price. side: 0 bid, 1 ask.
  void set(std::uint8_t side, std::int64_t price, std::int64_t qty) {
    auto& levels = sides_[side];
    // The best price is at the back, where most changes happen.
    const auto at = std::ranges::partition_point(levels, [&](const Level& level) {
      return side == 0 ? level.price < price : level.price > price;
    });
    const bool found = at != levels.end() && at->price == price;
    if (qty == 0) {
      if (found) levels.erase(at);
    } else if (found) {
      at->qty = qty;
    } else {
      levels.insert(at, Level{price, qty});
    }
  }

  [[nodiscard]] bool empty() const { return sides_[0].empty() || sides_[1].empty(); }
  [[nodiscard]] std::int64_t best(std::uint8_t side) const { return sides_[side].back().price; }
  [[nodiscard]] std::size_t depth(std::uint8_t side) const { return sides_[side].size(); }

  // A buy (dir 1) or sell (dir -1) of up to qty, not worse than limit. The book stays as it is:
  // the next update from the exchange doesn't know about a simulated order.
  [[nodiscard]] Taken take(int dir, std::int64_t qty, std::int64_t limit) const {
    const auto& levels = sides_[dir > 0 ? 1 : 0];
    Taken taken;
    for (auto level = levels.rbegin(); level != levels.rend() && taken.qty < qty; ++level) {
      if (dir > 0 ? level->price > limit : level->price < limit) break;
      const std::int64_t part = std::min(level->qty, qty - taken.qty);
      taken.qty += part;
      taken.value += value(level->price, part);
    }
    return taken;
  }

 private:
  struct Level {
    std::int64_t price;
    std::int64_t qty;
  };
  std::array<std::vector<Level>, 2> sides_;
};

}  // namespace hm::bt
