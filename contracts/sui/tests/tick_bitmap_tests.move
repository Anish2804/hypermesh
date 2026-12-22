#[test_only]
module hypermesh::tick_bitmap_tests;

use hypermesh::tick_bitmap::{Self, highest_bit, lowest_bit};

#[test]
fun bits_exhaustive() {
    256u64.do!(|i| {
        let bit = 1u256 << (i as u8);
        assert!(highest_bit(bit) == i && lowest_bit(bit) == i);
        assert!(highest_bit(bit | 1) == i);
        assert!(lowest_bit(bit | (1u256 << 255)) == i);
    });
}

#[test, expected_failure(abort_code = tick_bitmap::EEmpty)]
fun highest_bit_rejects_zero() { highest_bit(0); }

#[test, expected_failure(abort_code = tick_bitmap::EEmpty)]
fun lowest_bit_rejects_zero() { lowest_bit(0); }

#[test]
fun min_max_across_words() {
    let ctx = &mut tx_context::dummy();
    let mut set = tick_bitmap::new(ctx);
    let ticks = vector[70_000, 0, 255, 256, 65_535, 65_536, tick_bitmap::max_tick()];
    ticks.do!(|tick| set.insert(tick));
    set.insert(256); // no-op
    set.remove(12); // no-op
    assert!(set.lowest() == 0 && set.highest() == tick_bitmap::max_tick());
    // Ascending removal visits the ticks in order.
    vector[0, 255, 256, 65_535, 65_536, 70_000].do!(|tick| {
        assert!(set.lowest() == tick && set.contains(tick));
        set.remove(tick);
        assert!(!set.contains(tick));
    });
    assert!(set.lowest() == set.highest());
    set.remove(tick_bitmap::max_tick());
    assert!(set.is_empty());
    set.destroy_for_testing();
}

#[test, expected_failure(abort_code = tick_bitmap::ETickOutOfRange)]
fun insert_rejects_large_tick() {
    let mut set = tick_bitmap::new(&mut tx_context::dummy());
    set.insert(tick_bitmap::max_tick() + 1);
    set.destroy_for_testing();
}

#[test, expected_failure(abort_code = tick_bitmap::EEmpty)]
fun lowest_rejects_empty() {
    let set = tick_bitmap::new(&mut tx_context::dummy());
    set.lowest();
    set.destroy_for_testing();
}

#[test, expected_failure(abort_code = tick_bitmap::EEmpty)]
fun highest_rejects_empty() {
    let set = tick_bitmap::new(&mut tx_context::dummy());
    set.highest();
    set.destroy_for_testing();
}
