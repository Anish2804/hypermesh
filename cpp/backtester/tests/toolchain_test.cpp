// Toolchain smoke test: proves the C++20 / GoogleTest / sanitizer pipeline is
// wired correctly in CI. Real backtester tests replace this in Phase 8.
#include <bit>
#include <cstdint>
#include <span>
#include <vector>

#include <gtest/gtest.h>

#include "hm/bt/version.hpp"

TEST(Toolchain, SchemaVersionIsZeroBeforePhase8) { EXPECT_EQ(hm::bt::kEventSchemaVersion, 0); }

TEST(Toolchain, LittleEndianHostAssumedByEventLog) {
  // The shared binary event log is little-endian; fail loudly on other hosts.
  EXPECT_EQ(std::endian::native, std::endian::little);
}

TEST(Toolchain, Cxx20SpanOverHeapIsSanitizerClean) {
  std::vector<std::int64_t> v(64);
  std::span<std::int64_t> s{v};
  std::int64_t acc = 0;
  for (std::size_t i = 0; i < s.size(); ++i) {
    s[i] = static_cast<std::int64_t>(i);
    acc += s[i];
  }
  EXPECT_EQ(acc, 63 * 64 / 2);
}
