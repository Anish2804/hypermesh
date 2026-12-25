find_package(Threads REQUIRED)
add_library(hm_backtester INTERFACE)
target_include_directories(hm_backtester INTERFACE ${CMAKE_CURRENT_SOURCE_DIR}/include)
target_link_libraries(hm_backtester INTERFACE Threads::Threads)

add_executable(hm-backtest src/main.cpp)
target_link_libraries(hm-backtest PRIVATE hm_backtester)

add_executable(hm_backtester_tests tests/log_and_book_test.cpp tests/engine_test.cpp tests/stats_test.cpp)
target_link_libraries(hm_backtester_tests PRIVATE hm_backtester GTest::gtest_main)
include(GoogleTest)
gtest_discover_tests(hm_backtester_tests)

if(HM_BUILD_BENCH)
  add_executable(hm_backtester_bench bench/replay_bench.cpp)
  target_link_libraries(hm_backtester_bench PRIVATE hm_backtester benchmark::benchmark_main)
endif()
