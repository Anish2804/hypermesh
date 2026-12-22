/// Set of price ticks in [0, 2^24) with constant-cost minimum and maximum.
///
/// Three levels of 256-bit words: a set bit in one level means the word below it is non-empty.
/// Every operation touches at most two dynamic fields, however many ticks are in use.
module hypermesh::tick_bitmap;

use sui::table::{Self, Table};

/// Tick is outside [0, 2^24).
const ETickOutOfRange: u64 = 0;
const EEmpty: u64 = 1;

const MAX_TICK: u64 = (1 << 24) - 1;

public struct TickBitmap has store {
    /// Bit i: `mid[i]` is non-empty.
    root: u256,
    /// Key `tick >> 16`, bit `(tick >> 8) & 255`.
    mid: Table<u64, u256>,
    /// Key `tick >> 8`, bit `tick & 255`.
    leaf: Table<u64, u256>,
}

public(package) fun new(ctx: &mut TxContext): TickBitmap {
    TickBitmap { root: 0, mid: table::new(ctx), leaf: table::new(ctx) }
}

/// Adds a tick. Adding a present tick is a no-op.
public(package) fun insert(self: &mut TickBitmap, tick: u64) {
    assert!(tick <= MAX_TICK, ETickOutOfRange);
    set_bit(&mut self.leaf, tick >> 8, tick & 255);
    set_bit(&mut self.mid, tick >> 16, (tick >> 8) & 255);
    self.root = self.root | mask(tick >> 16);
}

/// Removes a tick. Removing an absent tick is a no-op.
public(package) fun remove(self: &mut TickBitmap, tick: u64) {
    if (!self.contains(tick)) return;
    if (!clear_bit(&mut self.leaf, tick >> 8, tick & 255)) return;
    if (!clear_bit(&mut self.mid, tick >> 16, (tick >> 8) & 255)) return;
    self.root = self.root ^ mask(tick >> 16);
}

public fun is_empty(self: &TickBitmap): bool { self.root == 0 }

public fun contains(self: &TickBitmap, tick: u64): bool {
    let key = tick >> 8;
    self.leaf.contains(key) && (self.leaf[key] & mask(tick & 255)) != 0
}

public fun lowest(self: &TickBitmap): u64 {
    assert!(self.root != 0, EEmpty);
    let high = lowest_bit(self.root);
    let middle = (high << 8) | lowest_bit(self.mid[high]);
    (middle << 8) | lowest_bit(self.leaf[middle])
}

public fun highest(self: &TickBitmap): u64 {
    assert!(self.root != 0, EEmpty);
    let high = highest_bit(self.root);
    let middle = (high << 8) | highest_bit(self.mid[high]);
    (middle << 8) | highest_bit(self.leaf[middle])
}

public fun max_tick(): u64 { MAX_TICK }

/// Index of the highest set bit. `word` must be non-zero.
public fun highest_bit(word: u256): u64 {
    assert!(word != 0, EEmpty);
    let mut word = word;
    let mut index = 0u64;
    if (word >> 128 != 0) { word = word >> 128; index = index + 128 };
    if (word >> 64 != 0) { word = word >> 64; index = index + 64 };
    if (word >> 32 != 0) { word = word >> 32; index = index + 32 };
    if (word >> 16 != 0) { word = word >> 16; index = index + 16 };
    if (word >> 8 != 0) { word = word >> 8; index = index + 8 };
    if (word >> 4 != 0) { word = word >> 4; index = index + 4 };
    if (word >> 2 != 0) { word = word >> 2; index = index + 2 };
    if (word >> 1 != 0) { index = index + 1 };
    index
}

/// Index of the lowest set bit. `word` must be non-zero.
public fun lowest_bit(word: u256): u64 {
    assert!(word != 0, EEmpty);
    // word & -word isolates the lowest set bit; Move has no negation, so clear it instead.
    highest_bit(word ^ (word & (word - 1)))
}

fun mask(bit: u64): u256 { 1u256 << (bit as u8) }

fun set_bit(words: &mut Table<u64, u256>, key: u64, bit: u64) {
    if (words.contains(key)) {
        let word = &mut words[key];
        *word = *word | mask(bit);
    } else {
        words.add(key, mask(bit));
    }
}

/// Clears a set bit. Returns true when the word became empty and was deleted.
fun clear_bit(words: &mut Table<u64, u256>, key: u64, bit: u64): bool {
    let word = &mut words[key];
    *word = *word ^ mask(bit);
    let emptied = *word == 0;
    if (emptied) { words.remove(key); };
    emptied
}

#[test_only]
public fun destroy_for_testing(self: TickBitmap) {
    let TickBitmap { root: _, mid, leaf } = self;
    mid.drop();
    leaf.drop();
}
