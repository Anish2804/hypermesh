#pragma once
// Integer arithmetic of docs/specs/backtester.md: 1e-8 USDC, 1e-8 ETH, ppm. Rounds toward zero.

#include <cstdint>

namespace hm::bt {

__extension__ using i128 = __int128;

inline constexpr std::int64_t kUnit = 100'000'000;
inline constexpr std::int64_t kMillion = 1'000'000;

constexpr std::int64_t mul_div(std::int64_t a, std::int64_t b, std::int64_t c) {
  return static_cast<std::int64_t>(static_cast<i128>(a) * b / c);
}
constexpr std::int64_t value(std::int64_t price, std::int64_t qty) {
  return mul_div(price, qty, kUnit);
}
constexpr std::int64_t ppm(std::int64_t x, std::int64_t rate) { return mul_div(x, rate, kMillion); }

}  // namespace hm::bt
