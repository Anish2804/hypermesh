#[test_only]
module hypermesh::orderbook_tests;

use hypermesh::orderbook::{Self, BookCap, OrderBook};
use hypermesh::tick_bitmap;
use sui::coin;
use sui::test_scenario::{Self as ts, Scenario};

public struct BASE has drop {}
public struct QUOTE has drop {}

const ALICE: address = @0xA;
const BOB: address = @0xB;
const CAROL: address = @0xC;
const LOT: u64 = 1_000;
const TICK: u64 = 10;
const FEE: u64 = 30; // 0.3%

const GTC: u8 = 0;
const IOC: u8 = 1;
const FOK: u8 = 2;
const POST: u8 = 3;

fun begin(): Scenario {
    let mut s = ts::begin(ALICE);
    let cap = orderbook::create_book<BASE, QUOTE>(LOT, TICK, 2, FEE, s.ctx());
    transfer::public_transfer(cap, ALICE);
    s
}

/// Pays exactly the worst-case cost. Returns (base out, quote out, order id).
fun bid(s: &mut Scenario, who: address, tick: u64, lots: u64, mode: u8): (u64, u64, u64) {
    bid_with(s, who, tick * TICK * lots, tick, lots, mode, 100)
}

fun bid_with(
    s: &mut Scenario, who: address, funds: u64, tick: u64, lots: u64, mode: u8, matches: u64,
): (u64, u64, u64) {
    s.next_tx(who);
    let mut book = s.take_shared<OrderBook<BASE, QUOTE>>();
    let coin = coin::mint_for_testing(funds, s.ctx());
    let (base, quote, id) = book.place_bid(coin, tick, lots, mode, matches, s.ctx());
    book.assert_well_formed();
    ts::return_shared(book);
    (base.burn_for_testing(), quote.burn_for_testing(), id)
}

fun ask(s: &mut Scenario, who: address, tick: u64, lots: u64, mode: u8): (u64, u64, u64) {
    ask_with(s, who, LOT * lots, tick, lots, mode, 100)
}

fun ask_with(
    s: &mut Scenario, who: address, funds: u64, tick: u64, lots: u64, mode: u8, matches: u64,
): (u64, u64, u64) {
    s.next_tx(who);
    let mut book = s.take_shared<OrderBook<BASE, QUOTE>>();
    let coin = coin::mint_for_testing(funds, s.ctx());
    let (base, quote, id) = book.place_ask(coin, tick, lots, mode, matches, s.ctx());
    book.assert_well_formed();
    ts::return_shared(book);
    (base.burn_for_testing(), quote.burn_for_testing(), id)
}

fun cancel(s: &mut Scenario, who: address, id: u64): (u64, u64) {
    s.next_tx(who);
    let mut book = s.take_shared<OrderBook<BASE, QUOTE>>();
    let (base, quote) = book.cancel(id, s.ctx());
    book.assert_well_formed();
    ts::return_shared(book);
    (base.burn_for_testing(), quote.burn_for_testing())
}

fun collect(s: &mut Scenario, who: address): (u64, u64) {
    s.next_tx(who);
    let mut book = s.take_shared<OrderBook<BASE, QUOTE>>();
    let (base, quote) = book.withdraw_proceeds(s.ctx());
    ts::return_shared(book);
    (base.burn_for_testing(), quote.burn_for_testing())
}

macro fun inspect($s: &mut Scenario, $f: |&OrderBook<BASE, QUOTE>|) {
    let s = $s;
    s.next_tx(@0x0);
    let book = s.take_shared<OrderBook<BASE, QUOTE>>();
    $f(&book);
    ts::return_shared(book);
}

fun fee(amount: u64): u64 { orderbook::fee_amount(amount, FEE) }

// === Matching ===

#[test]
fun price_priority_then_time_priority() {
    let mut s = begin();
    let (_, _, late_price) = s.ask(ALICE, 101, 5, GTC);
    let (_, _, first) = s.ask(ALICE, 100, 5, GTC);
    let (_, _, second) = s.ask(BOB, 100, 5, GTC);
    // Takes all of `first`, then 2 of `second`; trades at 100 although willing to pay 101.
    let (base, quote, id) = s.bid(CAROL, 101, 7, GTC);
    assert!(base == 7 * LOT - fee(7 * LOT) && quote == 7 * TICK && id == 0);
    s.inspect!(|book| {
        assert!(!book.has_order(first));
        let (owner, is_bid, tick, lots) = book.order_info(second);
        assert!(owner == BOB && !is_bid && tick == 100 && lots == 3);
        assert!(book.has_order(late_price) && book.depth(false, 100) == 3);
        assert!(book.best_ask() == option::some(100) && book.best_bid() == option::none());
        assert!(book.depth(true, 100) == 0);
        let (base_fees, quote_fees) = book.fees();
        assert!(base_fees == fee(7 * LOT) && quote_fees == 0);
    });
    let (_, quote) = s.collect(ALICE);
    assert!(quote == 5 * 100 * TICK);
    let (_, quote) = s.collect(BOB);
    assert!(quote == 2 * 100 * TICK);
    s.end();
}

#[test]
fun ask_takes_best_bids_and_rests_remainder() {
    let mut s = begin();
    s.bid(ALICE, 99, 4, GTC);
    s.bid(BOB, 100, 4, GTC);
    let (base, quote, id) = s.ask(CAROL, 99, 10, GTC);
    let gross = 4 * 100 * TICK + 4 * 99 * TICK;
    assert!(base == 0 && quote == gross - fee(gross) && id != 0);
    s.inspect!(|book| {
        assert!(book.best_ask() == option::some(99) && book.best_bid() == option::none());
        assert!(book.depth(false, 99) == 2);
    });
    let (base, _) = s.collect(BOB);
    assert!(base == 4 * LOT);
    s.end();
}

#[test]
fun immediate_or_cancel_returns_remainder() {
    let mut s = begin();
    s.ask(ALICE, 100, 3, GTC);
    let (base, quote, id) = s.bid(BOB, 100, 5, IOC);
    assert!(base == 3 * LOT - fee(3 * LOT) && quote == 2 * 100 * TICK && id == 0);
    s.inspect!(|book| assert!(book.best_bid().is_none() && book.best_ask().is_none()));
    s.end();
}

#[test]
fun fill_or_kill_fills_fully() {
    let mut s = begin();
    s.ask(ALICE, 100, 5, GTC);
    let (base, _, _) = s.bid(BOB, 100, 5, FOK);
    assert!(base == 5 * LOT - fee(5 * LOT));
    s.end();
}

#[test, expected_failure(abort_code = orderbook::ENotFilled)]
fun fill_or_kill_rejects_partial() {
    let mut s = begin();
    s.ask(ALICE, 100, 4, GTC);
    s.bid(BOB, 100, 5, FOK);
    s.end();
}

#[test]
fun post_only_rests() {
    let mut s = begin();
    s.ask(ALICE, 101, 5, POST);
    let (_, _, id) = s.bid(BOB, 100, 5, POST);
    assert!(id == 2);
    s.end();
}

#[test, expected_failure(abort_code = orderbook::EWouldMatch)]
fun post_only_bid_rejects_crossing() {
    let mut s = begin();
    s.ask(ALICE, 100, 5, GTC);
    s.bid(BOB, 100, 5, POST);
    s.end();
}

#[test, expected_failure(abort_code = orderbook::EWouldMatch)]
fun post_only_ask_rejects_crossing() {
    let mut s = begin();
    s.bid(ALICE, 100, 5, GTC);
    s.ask(BOB, 100, 5, POST);
    s.end();
}

/// The older order is cancelled and credited; the new one trades with others only.
#[test]
fun self_trade_cancels_resting_order() {
    let mut s = begin();
    let (_, _, own) = s.ask(ALICE, 100, 5, GTC);
    s.ask(BOB, 100, 5, GTC);
    let (base, _, _) = s.bid(ALICE, 100, 5, GTC);
    assert!(base == 5 * LOT - fee(5 * LOT));
    s.inspect!(|book| {
        assert!(!book.has_order(own));
        let (base, quote) = book.proceeds_of(ALICE);
        assert!(base == 5 * LOT && quote == 0);
    });
    s.end();
}

/// Stopping at the match limit must not leave a crossed book.
#[test]
fun match_limit_returns_crossing_remainder() {
    let mut s = begin();
    3u64.do!(|_| { s.ask(ALICE, 100, 2, GTC); });
    let (base, quote, id) = s.bid_with(BOB, 6 * 100 * TICK, 100, 6, GTC, 2);
    assert!(base == 4 * LOT - fee(4 * LOT) && quote == 2 * 100 * TICK && id == 0);
    s.inspect!(|book| assert!(book.depth(false, 100) == 2 && book.best_bid().is_none()));
    s.end();
}

/// A remainder below the minimum size is returned instead of resting as dust.
#[test]
fun dust_remainder_is_returned() {
    let mut s = begin();
    s.ask(ALICE, 100, 4, GTC);
    let (_, quote, id) = s.bid(BOB, 100, 5, GTC);
    assert!(quote == 100 * TICK && id == 0);
    s.end();
}

#[test]
fun surplus_payment_is_returned() {
    let mut s = begin();
    let (_, quote, id) = s.bid_with(ALICE, 5_000, 100, 2, GTC, 1);
    assert!(quote == 5_000 - 2 * 100 * TICK && id == 1);
    let (base, _, _) = s.ask_with(BOB, 5 * LOT, 200, 2, GTC, 1);
    assert!(base == 3 * LOT);
    s.end();
}

// === Cancel and proceeds ===

#[test]
fun cancel_head_middle_and_tail() {
    let mut s = begin();
    let ids = vector::tabulate!(4, |i| { let (_, _, id) = s.bid(ALICE, 100, 2 + i, GTC); id });
    let (_, quote) = s.cancel(ALICE, ids[1]);
    assert!(quote == 3 * 100 * TICK);
    s.cancel(ALICE, ids[0]);
    s.cancel(ALICE, ids[3]);
    s.inspect!(|book| assert!(book.depth(true, 100) == 4));
    s.cancel(ALICE, ids[2]);
    s.inspect!(|book| assert!(book.best_bid().is_none()));
    let (_, _, id) = s.ask(ALICE, 100, 2, GTC);
    let (base, _) = s.cancel(ALICE, id);
    assert!(base == 2 * LOT);
    s.end();
}

/// After a partial fill, only the unfilled part comes back.
#[test]
fun cancel_after_partial_fill() {
    let mut s = begin();
    let (_, _, id) = s.ask(ALICE, 100, 5, GTC);
    s.bid(BOB, 100, 2, IOC);
    let (base, _) = s.cancel(ALICE, id);
    assert!(base == 3 * LOT);
    let (_, quote) = s.collect(ALICE);
    assert!(quote == 2 * 100 * TICK);
    s.end();
}

#[test, expected_failure(abort_code = orderbook::ENotOwner)]
fun cancel_rejects_stranger() {
    let mut s = begin();
    let (_, _, id) = s.bid(ALICE, 100, 2, GTC);
    s.cancel(BOB, id);
    s.end();
}

#[test, expected_failure(abort_code = orderbook::EOrderNotFound)]
fun cancel_rejects_missing_order() {
    let mut s = begin();
    s.cancel(ALICE, 1);
    s.end();
}

#[test, expected_failure(abort_code = orderbook::EOrderNotFound)]
fun order_info_rejects_missing_order() {
    let mut s = begin();
    s.inspect!(|book| { book.order_info(1); });
    s.end();
}

#[test, expected_failure(abort_code = orderbook::ENoProceeds)]
fun withdraw_rejects_without_proceeds() {
    let mut s = begin();
    s.collect(ALICE);
    s.end();
}

// === Input validation ===

#[test, expected_failure(abort_code = orderbook::EInvalidTick)]
fun rejects_zero_tick() { let mut s = begin(); s.bid(ALICE, 0, 2, GTC); s.end(); }

#[test, expected_failure(abort_code = orderbook::EInvalidTick)]
fun rejects_large_tick() {
    let mut s = begin();
    s.ask(ALICE, tick_bitmap::max_tick() + 1, 2, GTC);
    s.end();
}

#[test, expected_failure(abort_code = orderbook::EQuantityTooSmall)]
fun rejects_small_quantity() { let mut s = begin(); s.bid(ALICE, 100, 1, GTC); s.end(); }

#[test, expected_failure(abort_code = orderbook::EInvalidMode)]
fun rejects_unknown_mode() { let mut s = begin(); s.bid(ALICE, 100, 2, 4); s.end(); }

#[test, expected_failure(abort_code = orderbook::EInvalidMatchLimit)]
fun rejects_zero_match_limit() {
    let mut s = begin();
    s.bid_with(ALICE, 2_000, 100, 2, GTC, 0);
    s.end();
}

#[test, expected_failure(abort_code = orderbook::EInvalidMatchLimit)]
fun rejects_large_match_limit() {
    let mut s = begin();
    s.bid_with(ALICE, 2_000, 100, 2, GTC, 101);
    s.end();
}

#[test, expected_failure(abort_code = orderbook::EInsufficientFunds)]
fun rejects_underfunded_bid() {
    let mut s = begin();
    s.bid_with(ALICE, 1_999, 100, 2, GTC, 1);
    s.end();
}

#[test, expected_failure(abort_code = orderbook::EInsufficientFunds)]
fun rejects_underfunded_ask() {
    let mut s = begin();
    s.ask_with(ALICE, 2 * LOT - 1, 100, 2, GTC, 1);
    s.end();
}

#[test, expected_failure(abort_code = orderbook::EOverflow)]
fun rejects_quote_overflow() {
    let mut s = begin();
    s.bid_with(ALICE, 1, 1 << 20, 1 << 45, GTC, 1);
    s.end();
}

#[test, expected_failure(abort_code = orderbook::EOverflow)]
fun rejects_base_overflow() {
    let mut s = begin();
    s.ask_with(ALICE, 1, 1, 1 << 60, GTC, 1);
    s.end();
}

// === Management ===

macro fun with_cap($s: &mut Scenario, $f: |&BookCap, &mut OrderBook<BASE, QUOTE>, &mut TxContext|) {
    let s = $s;
    s.next_tx(ALICE);
    let cap = s.take_from_sender<BookCap>();
    let mut book = s.take_shared<OrderBook<BASE, QUOTE>>();
    $f(&cap, &mut book, s.ctx());
    ts::return_shared(book);
    s.return_to_sender(cap);
}

#[test]
fun fees_and_configuration() {
    let mut s = begin();
    s.ask(ALICE, 100, 5, GTC);
    s.bid(BOB, 100, 3, IOC);
    s.with_cap!(|cap, book, ctx| {
        let (base, quote) = orderbook::withdraw_fees(cap, book, ctx);
        let (base, quote) = (base.burn_for_testing(), quote.burn_for_testing());
        assert!(base == fee(3 * LOT) && quote == 0);
        orderbook::configure(cap, book, 0, false);
        assert!(book.taker_fee_bps() == 0 && !book.is_paused());
    });
    let (base, _, _) = s.bid(BOB, 100, 2, IOC);
    assert!(base == 2 * LOT);
    s.end();
}

#[test]
fun pause_keeps_exits_open() {
    let mut s = begin();
    let (_, _, id) = s.ask(ALICE, 100, 5, GTC);
    s.bid(BOB, 100, 3, IOC);
    s.with_cap!(|cap, book, _| orderbook::configure(cap, book, FEE, true));
    s.cancel(ALICE, id);
    s.collect(ALICE);
    s.end();
}

#[test, expected_failure(abort_code = orderbook::EPaused)]
fun pause_blocks_orders() {
    let mut s = begin();
    s.with_cap!(|cap, book, _| orderbook::configure(cap, book, FEE, true));
    s.bid(ALICE, 100, 2, GTC);
    s.end();
}

#[test, expected_failure(abort_code = orderbook::EInvalidConfig)]
fun configure_rejects_high_fee() {
    let mut s = begin();
    s.with_cap!(|cap, book, _| orderbook::configure(cap, book, 101, false));
    s.end();
}

fun use_foreign_cap(configure: bool) {
    let mut s = begin();
    s.next_tx(BOB);
    let cap = orderbook::create_book<QUOTE, BASE>(1, 1, 1, 0, s.ctx());
    let mut book = s.take_shared<OrderBook<BASE, QUOTE>>();
    if (configure) {
        orderbook::configure(&cap, &mut book, 0, true);
    } else {
        let (base, quote) = orderbook::withdraw_fees(&cap, &mut book, s.ctx());
        base.burn_for_testing();
        quote.burn_for_testing();
    };
    ts::return_shared(book);
    transfer::public_transfer(cap, BOB);
    s.end();
}

#[test, expected_failure(abort_code = orderbook::EWrongCap)]
fun configure_rejects_foreign_cap() { use_foreign_cap(true) }

#[test, expected_failure(abort_code = orderbook::EWrongCap)]
fun withdraw_fees_rejects_foreign_cap() { use_foreign_cap(false) }

fun create(lot: u64, tick: u64, min: u64, fee: u64) {
    let mut s = ts::begin(ALICE);
    let cap = orderbook::create_book<BASE, QUOTE>(lot, tick, min, fee, s.ctx());
    transfer::public_transfer(cap, ALICE);
    s.end();
}

#[test, expected_failure(abort_code = orderbook::EInvalidConfig)]
fun create_rejects_zero_lot() { create(0, 1, 1, 0) }

#[test, expected_failure(abort_code = orderbook::EInvalidConfig)]
fun create_rejects_zero_tick() { create(1, 0, 1, 0) }

#[test, expected_failure(abort_code = orderbook::EInvalidConfig)]
fun create_rejects_zero_minimum() { create(1, 1, 0, 0) }

#[test, expected_failure(abort_code = orderbook::EInvalidConfig)]
fun create_rejects_high_fee() { create(1, 1, 1, 101) }

#[test, expected_failure(abort_code = orderbook::EInvalidConfig)]
fun create_rejects_same_coin() {
    let mut s = ts::begin(ALICE);
    let cap = orderbook::create_book<BASE, BASE>(1, 1, 1, 0, s.ctx());
    transfer::public_transfer(cap, ALICE);
    s.end();
}

#[test]
fun mode_getters_match_wire_values() {
    assert!(orderbook::good_till_cancelled() == GTC && orderbook::immediate_or_cancel() == IOC);
    assert!(orderbook::fill_or_kill() == FOK && orderbook::post_only() == POST);
}

#[test]
fun fee_rounds_up_and_never_exceeds_amount() {
    assert!(orderbook::fee_amount(0, 30) == 0 && orderbook::fee_amount(1, 30) == 1);
    assert!(orderbook::fee_amount(10_000, 30) == 30 && orderbook::fee_amount(10_001, 30) == 31);
    let max = std::u64::max_value!();
    assert!(orderbook::fee_amount(max, 10_000) == max && orderbook::fee_amount(max, 0) == 0);
}

// === Differential fuzz against a naive reference matcher ===

public struct RefOrder has copy, drop { id: u64, owner: address, is_bid: bool, tick: u64, lots: u64 }

public struct Reference has drop {
    /// Resting orders, oldest first.
    orders: vector<RefOrder>,
    next_id: u64,
    /// Uncollected proceeds of the three traders.
    base: vector<u64>,
    quote: vector<u64>,
    base_fees: u64,
    quote_fees: u64,
}

fun next(state: &mut u64): u64 {
    let mut x = *state;
    x = x ^ (x >> 12);
    x = x ^ (x << 25);
    x = x ^ (x >> 27);
    *state = x;
    (((x as u128) * 0x2545F4914F6CDD1D) >> 32 & 0xffffffff) as u64
}

/// Index of the best order that `is_bid` at `tick` would trade with: linear scan, strict
/// improvement only, so the oldest order wins ties.
fun best_match(r: &Reference, is_bid: bool, tick: u64): Option<u64> {
    let mut best = option::none<u64>();
    r.orders.length().do!(|i| {
        let o = &r.orders[i];
        let crosses = if (is_bid) o.tick <= tick else o.tick >= tick;
        if (o.is_bid != is_bid && crosses) {
            let better = best.is_none() || {
                let b = r.orders[*best.borrow()].tick;
                if (is_bid) o.tick < b else o.tick > b
            };
            if (better) best = option::some(i);
        }
    });
    best
}

/// Returns the expected (base out, quote out, order id).
fun reference_place(
    r: &mut Reference, who: u64, is_bid: bool, tick: u64, lots: u64, mode: u8, limit: u64,
): (u64, u64, u64) {
    let owner = trader(who);
    let (mut remaining, mut matches, mut got_base, mut got_quote, mut spent) = (lots, 0, 0, 0, 0);
    loop {
        let found = best_match(r, is_bid, tick);
        if (remaining == 0 || matches == limit || found.is_none()) break;
        matches = matches + 1;
        let i = *found.borrow();
        let maker = r.orders[i];
        let m = trader_index(maker.owner);
        if (maker.owner == owner) {
            if (maker.is_bid) *&mut r.quote[m] = r.quote[m] + maker.lots * maker.tick * TICK
            else *&mut r.base[m] = r.base[m] + maker.lots * LOT;
            r.orders.remove(i);
            continue
        };
        let traded = remaining.min(maker.lots);
        let value = traded * maker.tick * TICK;
        if (is_bid) {
            got_base = got_base + traded * LOT;
            spent = spent + value;
            *&mut r.quote[m] = r.quote[m] + value;
        } else {
            got_quote = got_quote + value;
            *&mut r.base[m] = r.base[m] + traded * LOT;
        };
        remaining = remaining - traded;
        if (traded == maker.lots) { r.orders.remove(i); } else {
            r.orders[i].lots = maker.lots - traded;
        };
    };
    let mut id = 0;
    let mut rested = 0;
    if (mode == GTC && remaining >= 2 && best_match(r, is_bid, tick).is_none()) {
        id = r.next_id;
        r.next_id = id + 1;
        rested = remaining;
        r.orders.push_back(RefOrder { id, owner, is_bid, tick, lots: remaining });
    };
    r.base_fees = r.base_fees + fee(got_base);
    r.quote_fees = r.quote_fees + fee(got_quote);
    if (is_bid) (
        got_base - fee(got_base), tick * TICK * lots - spent - rested * tick * TICK, id,
    ) else ((remaining - rested) * LOT, got_quote - fee(got_quote), id)
}

fun trader(i: u64): address { vector[ALICE, BOB, CAROL][i] }

fun trader_index(who: address): u64 { if (who == ALICE) 0 else if (who == BOB) 1 else 2 }

#[random_test]
fun matches_reference_book(seed: u64) {
    let mut rng = seed | 1;
    let mut s = begin();
    let mut r = Reference {
        orders: vector[], next_id: 1, base: vector[0, 0, 0], quote: vector[0, 0, 0], base_fees: 0,
        quote_fees: 0,
    };
    // Coins that entered minus coins that left.
    let (mut net_base, mut net_quote) = (0, 0);
    40u64.do!(|_| {
        let who = next(&mut rng) % 3;
        if (next(&mut rng) % 5 == 0 && !r.orders.is_empty()) {
            let i = next(&mut rng) % r.orders.length();
            let order = r.orders.remove(i);
            let (base, quote) = s.cancel(order.owner, order.id);
            assert!(base == if (order.is_bid) 0 else order.lots * LOT);
            assert!(quote == if (order.is_bid) order.lots * order.tick * TICK else 0);
            net_base = net_base - base;
            net_quote = net_quote - quote;
        } else {
            let is_bid = next(&mut rng) % 2 == 0;
            // Narrow range across a bitmap word boundary, so orders cross often.
            let tick = 250 + next(&mut rng) % 12;
            let lots = 2 + next(&mut rng) % 9;
            let mode = if (next(&mut rng) % 4 == 0) IOC else GTC;
            let limit = 1 + next(&mut rng) % 4;
            let (want_base, want_quote, want_id) =
                reference_place(&mut r, who, is_bid, tick, lots, mode, limit);
            let (base, quote, id) = if (is_bid) {
                net_quote = net_quote + tick * TICK * lots;
                s.bid_with(trader(who), tick * TICK * lots, tick, lots, mode, limit)
            } else {
                net_base = net_base + lots * LOT;
                s.ask_with(trader(who), lots * LOT, tick, lots, mode, limit)
            };
            assert!(base == want_base && quote == want_quote && id == want_id);
            net_base = net_base - base;
            net_quote = net_quote - quote;
        };
        s.inspect!(|book| {
            r.orders.do_ref!(|o| {
                let (owner, is_bid, tick, lots) = book.order_info(o.id);
                assert!(owner == o.owner && is_bid == o.is_bid && tick == o.tick && lots == o.lots);
            });
            3u64.do!(|i| {
                let (base, quote) = book.proceeds_of(trader(i));
                assert!(base == r.base[i] && quote == r.quote[i]);
            });
            let (base_fees, quote_fees) = book.fees();
            assert!(base_fees == r.base_fees && quote_fees == r.quote_fees);
            // No coin is created or lost, and no extra order exists.
            let (base, quote) = book.total_held(vector[ALICE, BOB, CAROL]);
            assert!(base == net_base && quote == net_quote);
        });
    });
    s.end();
}

use fun bid as Scenario.bid;
use fun bid_with as Scenario.bid_with;
use fun ask as Scenario.ask;
use fun ask_with as Scenario.ask_with;
use fun cancel as Scenario.cancel;
use fun collect as Scenario.collect;
use fun inspect as Scenario.inspect;
use fun with_cap as Scenario.with_cap;
