//! The path from a raw log to a decision doesn't touch the heap. In its own file because it counts
//! every allocation of the process.
#![allow(clippy::unwrap_used)]

mod common;
use common::{LOGS, SEARCH, market};
use hm_normalizer::from_log;
use hm_strategies::market::Applied;

#[global_allocator]
static HEAP: dhat::Alloc = dhat::Alloc;

#[test]
fn no_allocations_from_raw_log_to_decision() {
    let _profiler = dhat::Profiler::builder().testing().build();
    let mut market = market();
    let (mut updates, mut found) = (0, 0);
    let before = dhat::HeapStats::get().total_blocks;
    for line in LOGS.lines() {
        let Some(update) = from_log(line.as_bytes()).unwrap() else {
            continue;
        };
        if let Applied::Changed(pool) = market.apply(&update) {
            updates += 1;
            found += u32::from(SEARCH.after_change(&market, pool).is_some());
        }
    }
    let allocations = dhat::HeapStats::get().total_blocks - before;
    println!("{updates} updates, {found} opportunities, {allocations} heap allocations");
    assert!(updates > 900 && found > 0);
    assert_eq!(allocations, 0);
    // The counter works. Counted afresh, because printing allocates while the test runner captures it.
    let before = dhat::HeapStats::get().total_blocks;
    drop(std::hint::black_box(Box::new([0u8; 64])));
    assert_eq!(dhat::HeapStats::get().total_blocks - before, 1);
}
