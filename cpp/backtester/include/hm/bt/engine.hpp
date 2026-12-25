#pragma once
// The strategy and its simulated execution, docs/specs/backtester.md. Deterministic: the result is
// a function of the events, the settings and the window.

#include <algorithm>
#include <cstdint>
#include <cstdlib>
#include <span>
#include <stdexcept>
#include <utility>
#include <vector>

#include "hm/bt/book.hpp"
#include "hm/bt/event.hpp"
#include "hm/bt/money.hpp"

namespace hm::bt {

inline constexpr std::int64_t kSecond = 1'000'000'000;
inline constexpr std::int64_t kSlot = 12 * kSecond;
inline constexpr std::int64_t kSlotOffset = 11 * kSecond;
inline constexpr std::int64_t kMaxImpact = 20'000;
inline constexpr std::int64_t kSampleSlots = 300;  // One equity sample per hour.

struct Settings {
  // Strategy, chosen by the parameter sweep. ppm and 1e-8 ETH.
  std::int64_t entry = 0;
  std::int64_t exit = 0;
  std::int64_t size = 2 * kUnit;
  // Market model.
  std::int64_t block_delay = 4 * kSecond;
  std::int64_t cex_latency = 100'000'000;
  std::int64_t cex_fee = 1'000;
  std::int64_t pool_fee = 500;
  std::int64_t slippage = 100;
  std::int64_t max_book_slippage = 2'000;
  std::int64_t tolerance = 500;
  std::int64_t gas_units = 150'000;
  std::int64_t priority_fee = 1'000'000'000;  // wei
  // Limits. Losses in 1e-8 USDC.
  std::int64_t max_position = 10 * kUnit;
  std::int64_t max_loss = 1'000 * kUnit;
  std::int64_t max_reverts = 20;
};

enum class FillKind : std::uint8_t { pool = 0, cex = 1, revert = 2, close = 3 };

struct Fill {
  std::int64_t ts;
  FillKind kind;
  int dir;             // Pool: 1 sells ETH. Binance: 1 buys ETH.
  std::int64_t price;  // Average, before Binance's fee and after the pool's
  std::int64_t qty;
  std::int64_t cost;  // Fee or gas
  std::int64_t cash;  // After this fill
};

struct Sample {
  std::int64_t ts;
  std::int64_t equity;
  std::int64_t position;
};

// Where the money of all trades came from and went. The parts add up to the profit.
struct Attribution {
  std::int64_t gap = 0;  // Price gap when deciding
  std::int64_t pool_fee = 0;
  std::int64_t cex_fee = 0;
  std::int64_t gas = 0;
  std::int64_t closing = 0;
  std::int64_t movement = 0;  // Impact, slippage and price changes until the fills
};

enum class Halt : std::uint8_t { none = 0, loss = 1, reverts = 2 };

struct Result {
  std::vector<Fill> fills;
  std::vector<Sample> samples;
  std::vector<std::int64_t> trades;  // Profit of each hedged pair, with its gas
  Attribution parts;
  std::int64_t profit = 0;
  std::int64_t first_price = 0;
  Halt halt = Halt::none;
  std::uint64_t hash = 14'695'981'039'346'656'037U;
};

class Engine {
 public:
  Engine(const Settings& settings, std::int64_t start, std::int64_t end) : s_(settings), end_(end) {
    if (s_.cex_latency <= 0 || s_.block_delay <= s_.cex_latency ||
        s_.block_delay + s_.cex_latency >= kSlot || s_.size <= 0) {
      throw std::invalid_argument("delays must fit into a slot, and the size must be positive");
    }
    const std::int64_t k = (start - kSlotOffset + kSlot - 1) / kSlot;
    slot_ = kSlotOffset + k * kSlot;
    next_ = slot_ + s_.block_delay - s_.cex_latency;
  }

  void on(const Event& e) {
    while (next_ <= e.ts) step();
    switch (e.kind) {
      case Kind::trade:
        last_ = e.price;
        break;
      case Kind::level:
        book_.set(e.side, e.price, e.qty);
        break;
      case Kind::reset:
        book_.reset();
        break;
      case Kind::pool:
        pool_ = {e.price, e.qty};
        break;
      case Kind::gas:
        base_fee_ = e.price;
        break;
    }
  }

  // Runs the clock to the end of the window and closes the position.
  Result finish() {
    while (next_ < end_) step();
    if (position_ != 0 && last_ > 0) {
      const std::int64_t held = std::abs(position_);
      const std::int64_t cost =
          ppm(value(last_, held), s_.cex_fee + s_.pool_fee + s_.slippage) + gas(last_);
      cash_ -= cost;
      r_.parts.closing -= cost;
      fill({end_, FillKind::close, position_ > 0 ? -1 : 1, last_, held, cost, cash_});
      position_ = 0;
    }
    sample(end_);
    r_.profit = equity();
    auto& p = r_.parts;
    p.movement = r_.profit - p.gap - p.pool_fee - p.cex_fee - p.gas - p.closing;
    return std::move(r_);
  }

 private:
  struct Pool {
    std::int64_t price = 0;
    std::int64_t depth = 0;
  };
  struct Order {
    int dir = 0;  // 0: none
    std::int64_t qty = 0;
    std::int64_t limit = 0;
    Pool before;
    std::int64_t gap = 0;
  };
  enum class Step : std::uint8_t { look, decide, hedge };

  void step() {
    const std::int64_t now = next_;
    switch (step_) {
      case Step::look:
        seen_ = last_;
        step_ = Step::decide;
        next_ = slot_ + s_.block_delay;
        break;
      case Step::decide:
        if (seen_ > 0 && pool_.price > 0 && base_fee_ >= 0) decide(now);
        step_ = Step::hedge;
        next_ = slot_ + s_.block_delay + s_.cex_latency;
        break;
      case Step::hedge:
        if (open_ != 0) hedge(now);
        step_ = Step::look;
        slot_ += kSlot;
        next_ = slot_ + s_.block_delay - s_.cex_latency;
        break;
    }
  }

  [[nodiscard]] std::int64_t gas(std::int64_t price) const {
    const i128 wei = static_cast<i128>(s_.gas_units) * (base_fee_ + s_.priority_fee);
    return static_cast<std::int64_t>(wei * price / 1'000'000'000'000'000'000);
  }

  // Price per ETH after impact and the pool's fee. Zero if the trade is too large for the pool.
  [[nodiscard]] std::int64_t execute(Pool pool, int dir, std::int64_t qty) const {
    if (pool.depth <= 0) return 0;
    const std::int64_t impact = mul_div(qty, 50, pool.depth);
    if (impact > kMaxImpact) return 0;
    const std::int64_t moved = pool.price - dir * ppm(pool.price, impact);
    return moved - dir * ppm(moved, s_.pool_fee);
  }

  void decide(std::int64_t now) {
    if (r_.first_price == 0) r_.first_price = seen_;
    settle(now);
    if (((slot_ - kSlotOffset) / kSlot) % kSampleSlots == 0) sample(now);
    if (r_.halt == Halt::none && equity() <= -s_.max_loss) r_.halt = Halt::loss;
    if (r_.halt == Halt::none && reverts_ >= s_.max_reverts) r_.halt = Halt::reverts;
    if (r_.halt != Halt::none || open_ != 0 || slot_ + 2 * kSlot > end_) return;
    for (const int dir : {1, -1}) {
      if (send(dir)) return;
    }
  }

  bool send(int dir) {
    const bool smaller = position_ * dir < 0;
    const std::int64_t qty = smaller ? std::min(s_.size, std::abs(position_)) : s_.size;
    if (std::abs(position_ + dir * qty) > s_.max_position) return false;
    const std::int64_t exec = execute(pool_, dir, qty);
    if (exec == 0) return false;
    const std::int64_t edge = mul_div(dir * (exec - seen_), kMillion, seen_) - s_.cex_fee -
                              s_.slippage - mul_div(gas(seen_), kMillion, value(seen_, qty));
    if (edge < (smaller ? s_.exit : s_.entry)) return false;
    order_ = {dir, qty, exec - dir * ppm(exec, s_.tolerance), pool_,
              dir * value(pool_.price - seen_, qty)};
    return true;
  }

  void settle(std::int64_t now) {
    if (order_.dir == 0) return;
    const Order order = order_;
    order_ = {};
    const int dir = order.dir;
    const bool before_is_worse =
        dir > 0 ? order.before.price < pool_.price : order.before.price > pool_.price;
    const Pool worse{before_is_worse ? order.before.price : pool_.price,
                     std::min(order.before.depth, pool_.depth)};
    const std::int64_t exec = execute(worse, dir, order.qty);
    const std::int64_t cost = gas(seen_);
    cash_ -= cost;
    r_.parts.gas -= cost;
    if (exec == 0 || dir * (exec - order.limit) < 0) {
      ++reverts_;
      fill({now, FillKind::revert, dir, exec, order.qty, cost, cash_});
      return;
    }
    reverts_ = 0;
    pair_start_ = cash_ + cost;
    cash_ += dir * value(exec, order.qty);
    eth_ -= dir * order.qty;
    position_ += dir * order.qty;
    r_.parts.gap += order.gap;
    r_.parts.pool_fee -= ppm(value(worse.price, order.qty), s_.pool_fee);
    open_ = dir * order.qty;
    fill({now, FillKind::pool, dir, exec, order.qty, cost, cash_});
  }

  void hedge(std::int64_t now) {
    const int dir = open_ > 0 ? 1 : -1;
    const std::int64_t want = std::abs(open_);
    Taken taken;
    if (book_.empty()) {
      const std::int64_t price = last_ + dir * ppm(last_, s_.slippage);
      taken = {want, value(price, want)};
    } else {
      taken = book_.take(dir, want, last_ + dir * ppm(last_, s_.max_book_slippage));
    }
    if (taken.qty == 0) return;
    const std::int64_t fee = ppm(taken.value, s_.cex_fee);
    cash_ -= dir * taken.value + fee;
    r_.parts.cex_fee -= fee;
    eth_ += dir * taken.qty;
    open_ -= dir * taken.qty;
    fill({now, FillKind::cex, dir, mul_div(taken.value, kUnit, taken.qty), taken.qty, fee, cash_});
    if (open_ == 0) r_.trades.push_back(cash_ - pair_start_);
  }

  // ETH is zero while everything is hedged.
  [[nodiscard]] std::int64_t equity() const { return cash_ + value(last_, eth_); }

  void sample(std::int64_t now) {
    r_.samples.push_back({now, equity(), position_});
    mix(now), mix(equity()), mix(position_);
  }

  void fill(const Fill& f) {
    r_.fills.push_back(f);
    mix(f.ts), mix(static_cast<std::int64_t>(f.kind)), mix(f.dir), mix(f.price), mix(f.qty),
        mix(f.cost), mix(f.cash);
  }

  // FNV-1a over 64-bit words.
  void mix(std::int64_t x) {
    r_.hash = (r_.hash ^ static_cast<std::uint64_t>(x)) * 1'099'511'628'211U;
  }

  Settings s_;
  std::int64_t end_;
  std::int64_t slot_ = 0;
  std::int64_t next_ = 0;
  Step step_ = Step::look;
  std::int64_t last_ = 0;
  std::int64_t seen_ = 0;
  Pool pool_;
  std::int64_t base_fee_ = -1;
  Book book_;
  Order order_;
  std::int64_t open_ = 0;  // Still to buy (or sell, if negative) on Binance
  std::int64_t cash_ = 0;
  std::int64_t eth_ = 0;
  std::int64_t position_ = 0;  // ETH sold in the pool and bought on Binance
  std::int64_t reverts_ = 0;
  std::int64_t pair_start_ = 0;
  Result r_;
};

// Replays the events of [start, end).
inline Result run(std::span<const Event> events, const Settings& settings, std::int64_t start,
                  std::int64_t end) {
  const auto first = std::ranges::lower_bound(events, start, {}, &Event::ts);
  const auto last = std::ranges::lower_bound(first, events.end(), end, {}, &Event::ts);
  Engine engine(settings, start, end);
  for (auto e = first; e != last; ++e) engine.on(*e);
  return engine.finish();
}

}  // namespace hm::bt
