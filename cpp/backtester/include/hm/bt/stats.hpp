#pragma once
// Statistics of a finished run. The only part of the backtester that uses floating point.

#include <algorithm>
#include <cmath>
#include <cstdint>
#include <cstdlib>
#include <numbers>
#include <span>
#include <vector>

#include "hm/bt/engine.hpp"

namespace hm::bt {

struct Stats {
  double profit = 0;  // USDC
  double sharpe = 0;  // Annualised from hourly returns, risk-free rate 0
  double sortino = 0;
  double calmar = 0;
  double max_drawdown = 0;  // USDC
  std::int64_t drawdown_hours = 0;
  double hit_rate = 0;
  double profit_factor = 0;  // 0 if there is no losing trade
  double turnover = 0;       // Traded value over capital, both venues
  double exposure = 0;       // Mean share of the position limit in use
  double var99 = 0;          // Hourly loss as a share of capital
  double cvar99 = 0;
  double hourly_sharpe = 0;
  double skew = 0;
  double kurtosis = 3;
  std::int64_t trades = 0;
  std::int64_t reverts = 0;
  std::int64_t hours = 0;
};

// Consecutive runs, seen as one: each starts where the money of the last ended.
struct Track {
  std::vector<std::int64_t> equity{0};
  std::vector<std::int64_t> position;
  std::vector<std::int64_t> trades;
  std::int64_t traded = 0;
  std::int64_t reverts = 0;

  void add(const Result& run) {
    const std::int64_t base = equity.back();
    for (const Sample& s : run.samples) {
      equity.push_back(base + s.equity);
      position.push_back(std::abs(s.position));
    }
    trades.insert(trades.end(), run.trades.begin(), run.trades.end());
    for (const Fill& f : run.fills) {
      if (f.kind == FillKind::revert) ++reverts;
      if (f.kind == FillKind::pool || f.kind == FillKind::cex) traded += value(f.price, f.qty);
    }
  }
};

inline double usdc(std::int64_t x) { return static_cast<double>(x) / static_cast<double>(kUnit); }

inline Stats statistics(const Track& track, std::int64_t capital, std::int64_t max_position) {
  Stats s;
  const double money = usdc(capital);
  std::vector<double> returns;
  for (std::size_t i = 1; i < track.equity.size(); ++i) {
    returns.push_back(usdc(track.equity[i] - track.equity[i - 1]) / money);
  }
  s.profit = usdc(track.equity.back());
  s.trades = static_cast<std::int64_t>(track.trades.size());
  s.reverts = track.reverts;
  s.hours = static_cast<std::int64_t>(returns.size());
  s.turnover = usdc(track.traded) / money;
  if (returns.size() < 2) return s;
  const auto n = static_cast<double>(returns.size());

  double mean = 0;
  for (const double r : returns) mean += r / n;
  double m2 = 0, m3 = 0, m4 = 0, below = 0;
  for (const double r : returns) {
    const double d = r - mean;
    m2 += d * d / n;
    m3 += d * d * d / n;
    m4 += d * d * d * d / n;
    below += std::min(r, 0.0) * std::min(r, 0.0) / n;
  }
  const double year = std::sqrt(24.0 * 365.0);
  if (m2 > 0) {
    s.hourly_sharpe = mean / std::sqrt(m2 * n / (n - 1));
    s.sharpe = s.hourly_sharpe * year;
    s.skew = m3 / std::pow(m2, 1.5);
    s.kurtosis = m4 / (m2 * m2);
  }
  if (below > 0) s.sortino = mean / std::sqrt(below) * year;

  std::int64_t peak = 0, worst = 0;
  std::size_t peak_at = 0;
  for (std::size_t i = 0; i < track.equity.size(); ++i) {
    if (track.equity[i] >= peak) {
      peak = track.equity[i];
      peak_at = i;
    }
    worst = std::max(worst, peak - track.equity[i]);
    s.drawdown_hours = std::max(s.drawdown_hours, static_cast<std::int64_t>(i - peak_at));
  }
  s.max_drawdown = usdc(worst);
  if (worst > 0) s.calmar = mean * 24 * 365 * money / s.max_drawdown;

  std::ranges::sort(returns);
  const auto tail = std::max<std::size_t>(1, returns.size() / 100);
  s.var99 = std::max(0.0, -returns[tail - 1]);
  for (std::size_t i = 0; i < tail; ++i) s.cvar99 -= returns[i] / static_cast<double>(tail);
  s.cvar99 = std::max(0.0, s.cvar99);

  std::int64_t won = 0, lost = 0, wins = 0;
  for (const std::int64_t t : track.trades) {
    if (t > 0) {
      won += t;
      ++wins;
    } else {
      lost -= t;
    }
  }
  if (s.trades > 0) s.hit_rate = static_cast<double>(wins) / static_cast<double>(s.trades);
  if (lost > 0) s.profit_factor = static_cast<double>(won) / static_cast<double>(lost);
  double held = 0;
  for (const std::int64_t p : track.position) held += static_cast<double>(p);
  s.exposure =
      held / static_cast<double>(track.position.size()) / static_cast<double>(max_position);
  return s;
}

inline double normal_cdf(double x) { return 0.5 * std::erfc(-x / std::numbers::sqrt2); }

inline double normal_quantile(double p) {
  double low = -40, high = 40;
  for (int i = 0; i < 200; ++i) {
    const double middle = (low + high) / 2;
    (normal_cdf(middle) < p ? low : high) = middle;
  }
  return (low + high) / 2;
}

// Bailey and Lopez de Prado, "The Deflated Sharpe Ratio" (2014): the probability that the true
// Sharpe ratio is above what the best of `trials` worthless strategies would show. `hourly` holds
// the Sharpe ratios of all trials, per hour.
inline double deflated_sharpe(const Stats& s, std::span<const double> hourly) {
  const auto n = static_cast<double>(hourly.size());
  if (hourly.size() < 2 || s.hours < 2) return 0;
  double mean = 0, variance = 0;
  for (const double x : hourly) mean += x / n;
  for (const double x : hourly) variance += (x - mean) * (x - mean) / (n - 1);
  const double luck =
      std::sqrt(variance) * ((1 - std::numbers::egamma) * normal_quantile(1 - 1 / n) +
                             std::numbers::egamma * normal_quantile(1 - 1 / (n * std::numbers::e)));
  const double x = s.hourly_sharpe;
  const double spread = 1 - s.skew * x + (s.kurtosis - 1) / 4 * x * x;
  if (spread <= 0) return 0;
  return normal_cdf((x - luck) * std::sqrt(static_cast<double>(s.hours) - 1) / std::sqrt(spread));
}

}  // namespace hm::bt
