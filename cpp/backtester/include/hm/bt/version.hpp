#pragma once
// Phase 0 scaffold: only the schema version constant shared with the Rust
// event schema lives here. The backtester engine arrives in Phase 8.
#include <cstdint>

namespace hm::bt {
// Bumped whenever the binary event-log layout shared with crates/hm-types changes.
inline constexpr std::uint16_t kEventSchemaVersion = 0;
}  // namespace hm::bt
