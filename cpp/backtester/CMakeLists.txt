add_library(hm_backtester INTERFACE)
target_include_directories(hm_backtester INTERFACE ${CMAKE_CURRENT_SOURCE_DIR}/include)

add_executable(hm_backtester_tests tests/toolchain_test.cpp)
target_link_libraries(hm_backtester_tests PRIVATE hm_backtester GTest::gtest_main)
include(GoogleTest)
gtest_discover_tests(hm_backtester_tests)

if(HM_BUILD_BENCH)
  add_executable(hm_backtester_bench bench/toolchain_bench.cpp)
  target_link_libraries(hm_backtester_bench PRIVATE hm_backtester benchmark::benchmark_main)
endif()
