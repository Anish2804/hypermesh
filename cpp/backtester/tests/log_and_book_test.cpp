#include <gtest/gtest.h>

#include <cstdio>
#include <filesystem>
#include <map>
#include <random>

#include "hm/bt/book.hpp"
#include "hm/bt/event.hpp"
#include "market.hpp"

namespace hm::bt {
namespace {

using namespace test;

class LogFile : public testing::Test {
 protected:
  void SetUp() override {
    path_ = std::filesystem::path(testing::TempDir()) /
            (std::string(testing::UnitTest::GetInstance()->current_test_info()->name()) + ".hmev");
  }
  void TearDown() override { std::filesystem::remove(path_); }

  void write(Header header, const std::vector<Event>& events, std::streamsize cut = 0) {
    std::ofstream file(path_, std::ios::binary);
    file.write(reinterpret_cast<const char*>(&header), sizeof header);
    file.write(reinterpret_cast<const char*>(events.data()),
               static_cast<std::streamsize>(events.size() * sizeof(Event)) - cut);
  }
  static Header header(std::uint64_t count) {
    Header h{kMagic, sizeof(Event), 0, count, 0};
    return h;
  }
  std::vector<Event> read() {
    std::vector<Event> events;
    read_log(path_.string(), events);
    return events;
  }
  std::filesystem::path path_;
};

TEST_F(LogFile, ReadsWhatWasWritten) {
  const std::vector<Event> events{trade(5, usd(2'000)), level(6, 1, usd(2'001), 7), gas(6, 9)};
  write(header(3), events);
  const auto back = read();
  ASSERT_EQ(back.size(), 3U);
  EXPECT_EQ(back[1].price, usd(2'001));
  EXPECT_EQ(back[1].side, 1);
  EXPECT_EQ(back[2].kind, Kind::gas);
}

TEST_F(LogFile, RefusesDamagedFiles) {
  const std::vector<Event> good{trade(5, 1), trade(6, 1)};
  EXPECT_THROW(read(), std::runtime_error);  // No file
  write(header(3), good);
  EXPECT_THROW(read(), std::runtime_error);
  write(header(2), good, 1);
  EXPECT_THROW(read(), std::runtime_error);
  Header other = header(2);
  other.magic[7] = '2';
  write(other, good);
  EXPECT_THROW(read(), std::runtime_error);
  for (const auto& break_it : std::vector<void (*)(Event&)>{
           [](Event& e) { e.ts = 4; }, [](Event& e) { e.kind = static_cast<Kind>(9); },
           [](Event& e) { e.side = 2; }, [](Event& e) { e.price = -1; },
           [](Event& e) { e.qty = -1; }}) {
    auto bad = good;
    break_it(bad[1]);
    write(header(2), bad);
    EXPECT_THROW(read(), std::runtime_error);
  }
  write(header(2), good);
  EXPECT_NO_THROW(read());
}

TEST_F(LogFile, RefusesFilesInTheWrongOrder) {
  write(header(1), {trade(5, 1)});
  std::vector<Event> events{trade(6, 1)};
  EXPECT_THROW(read_log(path_.string(), events), std::runtime_error);
}

TEST(Book, TakesFromTheBestPriceUpToTheLimit) {
  Book book;
  EXPECT_TRUE(book.empty());
  book.set(1, usd(101), 2 * kUnit);
  book.set(1, usd(100), kUnit);
  book.set(1, usd(103), 5 * kUnit);
  book.set(0, usd(99), kUnit);
  book.set(0, usd(98), kUnit);
  EXPECT_EQ(book.best(1), usd(100));
  EXPECT_EQ(book.best(0), usd(99));
  Taken t = book.take(1, 2 * kUnit, usd(200));
  EXPECT_EQ(t.qty, 2 * kUnit);
  EXPECT_EQ(t.value, usd(201));
  t = book.take(1, 9 * kUnit, usd(101));  // Partial: the limit excludes the last level
  EXPECT_EQ(t.qty, 3 * kUnit);
  EXPECT_EQ(t.value, usd(302));
  t = book.take(-1, 9 * kUnit, 0);  // Partial: the book is too small
  EXPECT_EQ(t.qty, 2 * kUnit);
  EXPECT_EQ(t.value, usd(197));
  EXPECT_EQ(book.take(-1, kUnit, usd(100)).qty, 0);
  book.reset();
  EXPECT_TRUE(book.empty());
}

TEST(Book, AgreesWithASortedMap) {
  std::mt19937_64 random(7);
  Book book;
  std::map<std::int64_t, std::int64_t> sides[2];
  for (int i = 0; i < 50'000; ++i) {
    const auto side = static_cast<std::uint8_t>(random() % 2);
    const auto price = static_cast<std::int64_t>(random() % 60 + (side == 1 ? 60 : 1)) * kUnit;
    const auto qty = random() % 3 == 0 ? 0 : static_cast<std::int64_t>(random() % 1'000'000'000);
    book.set(side, price, qty);
    if (qty == 0) {
      sides[side].erase(price);
    } else {
      sides[side][price] = qty;
    }
    ASSERT_EQ(book.depth(side), sides[side].size());
    if (book.empty()) continue;
    ASSERT_EQ(book.best(0), sides[0].rbegin()->first);
    ASSERT_EQ(book.best(1), sides[1].begin()->first);
    std::int64_t want = static_cast<std::int64_t>(random() % 5'000'000'000), left = want, paid = 0;
    for (const auto& [p, q] : sides[1]) {
      const auto part = std::min(q, left);
      paid += value(p, part);
      left -= part;
    }
    const Taken t = book.take(1, want, usd(1'000));
    ASSERT_EQ(t.qty, want - left);
    ASSERT_EQ(t.value, paid);
  }
}

}  // namespace
}  // namespace hm::bt
