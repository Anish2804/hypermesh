#pragma once
// The event log, docs/specs/event-log.md.

#include <array>
#include <bit>
#include <cstdint>
#include <fstream>
#include <limits>
#include <span>
#include <stdexcept>
#include <string>
#include <type_traits>
#include <vector>

namespace hm::bt {

static_assert(std::endian::native == std::endian::little);

enum class Kind : std::uint8_t { trade = 1, level = 2, reset = 3, pool = 4, gas = 5 };

struct Event {
  std::int64_t ts;
  std::int64_t source_ts;
  std::int64_t price;
  std::int64_t qty;
  std::uint64_t seq;
  Kind kind;
  std::uint8_t side;
  std::uint16_t source;
  std::uint32_t flags;
};
static_assert(sizeof(Event) == 48 && std::is_trivially_copyable_v<Event>);

inline constexpr std::array kMagic{'H', 'M', 'E', 'V', '0', '0', '0', '1'};

struct Header {
  std::array<char, 8> magic;
  std::uint32_t record_size;
  std::uint32_t zero;
  std::uint64_t count;
  std::uint64_t reserved;
};
static_assert(sizeof(Header) == 32);

inline void check(std::span<const Event> events) {
  std::int64_t before = std::numeric_limits<std::int64_t>::min();
  for (const Event& e : events) {
    const auto kind = static_cast<std::uint8_t>(e.kind);
    if (kind < 1 || kind > 5 || e.side > 1) throw std::runtime_error("unknown kind or side");
    if (e.ts < before) throw std::runtime_error("time goes backwards");
    if (e.price < 0 || e.qty < 0) throw std::runtime_error("negative price or amount");
    before = e.ts;
  }
}

// Appends the events of a file.
inline void read_log(const std::string& path, std::vector<Event>& events) {
  std::ifstream file(path, std::ios::binary | std::ios::ate);
  if (!file) throw std::runtime_error("can't open " + path);
  const auto bytes = static_cast<std::uint64_t>(file.tellg());
  Header header{};
  file.seekg(0);
  if (bytes < sizeof header || !file.read(reinterpret_cast<char*>(&header), sizeof header) ||
      header.magic != kMagic || header.record_size != sizeof(Event) ||
      (bytes - sizeof header) % sizeof(Event) != 0 ||
      header.count != (bytes - sizeof header) / sizeof(Event)) {
    throw std::runtime_error(path + " is not an event log or is cut off");
  }
  const std::size_t old = events.size();
  events.resize(old + header.count);
  file.read(reinterpret_cast<char*>(events.data() + old),
            static_cast<std::streamsize>(header.count * sizeof(Event)));
  if (!file) throw std::runtime_error("can't read " + path);
  // Also checks the step from the file before.
  check(std::span(events).subspan(old == 0 ? 0 : old - 1));
}

}  // namespace hm::bt
