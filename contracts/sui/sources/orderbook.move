/// On-chain central limit order book with price-time priority.
///
/// Units: a quantity is a number of lots (`lot_size` base units each) and a price is a tick
/// (`tick * tick_size` quote units per lot). Every trade is therefore exact in both coins:
/// there is no rounding except the taker fee, which rounds up.
///
/// Matching happens at the resting order's price, best price first and oldest first within a
/// price. The taker gets its proceeds and unspent input back as coins, so orders compose in a
/// transaction block. Makers collect proceeds with `withdraw_proceeds`. Resting orders and maker
/// proceeds are held as real `Balance`s, so the book can't owe more than it holds.
module hypermesh::orderbook;

use hypermesh::tick_bitmap::{Self, TickBitmap};
use std::type_name;
use sui::balance::{Self, Balance};
use sui::coin::{Self, Coin};
use sui::event;
use sui::table::{Self, Table};

// === Errors ===

const EInvalidConfig: u64 = 0;
const EWrongCap: u64 = 1;
const EPaused: u64 = 2;
/// Tick is zero or above the maximum.
const EInvalidTick: u64 = 3;
/// Quantity is below the book's minimum.
const EQuantityTooSmall: u64 = 4;
const EInvalidMode: u64 = 5;
/// `max_matches` is zero or above the limit.
const EInvalidMatchLimit: u64 = 6;
/// The coin doesn't cover the order.
const EInsufficientFunds: u64 = 7;
/// Price times quantity doesn't fit in u64.
const EOverflow: u64 = 8;
/// A post-only order would have traded.
const EWouldMatch: u64 = 9;
/// A fill-or-kill order couldn't be filled completely.
const ENotFilled: u64 = 10;
const EOrderNotFound: u64 = 11;
const ENotOwner: u64 = 12;
const ENoProceeds: u64 = 13;

// === Constants ===

const BPS: u64 = 10_000;
/// 1%.
const MAX_TAKER_FEE_BPS: u64 = 100;
/// Upper bound on resting orders one call may touch, to stay within transaction limits.
const MAX_MATCHES: u64 = 100;

/// Trade what crosses, rest the remainder.
const GOOD_TILL_CANCELLED: u8 = 0;
/// Trade what crosses, return the remainder.
const IMMEDIATE_OR_CANCEL: u8 = 1;
/// Trade the full quantity or abort.
const FILL_OR_KILL: u8 = 2;
/// Rest the full quantity or abort.
const POST_ONLY: u8 = 3;

// === Structs ===

public struct OrderBook<phantom Base, phantom Quote> has key {
    id: UID,
    lot_size: u64,
    tick_size: u64,
    min_lots: u64,
    taker_fee_bps: u64,
    paused: bool,
    /// Ids start at 1; 0 means "none" in the queue links.
    next_order_id: u64,
    bids: Side,
    asks: Side,
    orders: Table<u64, RestingOrder<Base, Quote>>,
    proceeds: Table<address, Proceeds<Base, Quote>>,
    base_fees: Balance<Base>,
    quote_fees: Balance<Quote>,
}

/// Controls the fee, pause switch and collected fees of one book. It can't touch orders.
public struct BookCap has key, store { id: UID, book: ID }

public struct Side has store { ticks: TickBitmap, levels: Table<u64, Level> }

/// FIFO queue of the orders at one price, linked by order id.
public struct Level has drop, store { head: u64, tail: u64, lots: u64 }

public struct RestingOrder<phantom Base, phantom Quote> has store {
    owner: address,
    is_bid: bool,
    tick: u64,
    /// Remaining quantity.
    lots: u64,
    prev: u64,
    next: u64,
    /// `lots * lot_size` for an ask, zero for a bid.
    base: Balance<Base>,
    /// `lots * tick * tick_size` for a bid, zero for an ask.
    quote: Balance<Quote>,
}

public struct Proceeds<phantom Base, phantom Quote> has store {
    base: Balance<Base>,
    quote: Balance<Quote>,
}

// === Events ===

public struct BookCreated has copy, drop {
    book: ID,
    lot_size: u64,
    tick_size: u64,
    min_lots: u64,
    taker_fee_bps: u64,
}

public struct OrderRested has copy, drop {
    book: ID,
    order_id: u64,
    owner: address,
    is_bid: bool,
    tick: u64,
    lots: u64,
}

public struct Trade has copy, drop {
    book: ID,
    maker_order_id: u64,
    maker: address,
    taker: address,
    taker_is_bid: bool,
    tick: u64,
    lots: u64,
}

public struct TakerFeePaid has copy, drop { book: ID, taker: address, in_base: bool, amount: u64 }

public struct OrderCancelled has copy, drop {
    book: ID,
    order_id: u64,
    owner: address,
    lots: u64,
    /// Removed because its owner's new order would have traded with it.
    self_trade: bool,
}

public struct BookConfigured has copy, drop { book: ID, taker_fee_bps: u64, paused: bool }

// === Book management ===

/// Creates and shares a book. Permissionless: whoever creates a book gets its capability.
public fun create_book<Base, Quote>(
    lot_size: u64,
    tick_size: u64,
    min_lots: u64,
    taker_fee_bps: u64,
    ctx: &mut TxContext,
): BookCap {
    assert!(
        lot_size > 0
            && tick_size > 0
            && min_lots > 0
            && taker_fee_bps <= MAX_TAKER_FEE_BPS
            && type_name::with_defining_ids<Base>() != type_name::with_defining_ids<Quote>(),
        EInvalidConfig,
    );
    let book = OrderBook<Base, Quote> {
        id: object::new(ctx),
        lot_size,
        tick_size,
        min_lots,
        taker_fee_bps,
        paused: false,
        next_order_id: 1,
        bids: new_side(ctx),
        asks: new_side(ctx),
        orders: table::new(ctx),
        proceeds: table::new(ctx),
        base_fees: balance::zero(),
        quote_fees: balance::zero(),
    };
    let id = object::id(&book);
    event::emit(BookCreated { book: id, lot_size, tick_size, min_lots, taker_fee_bps });
    transfer::share_object(book);
    BookCap { id: object::new(ctx), book: id }
}

/// Sets the taker fee and the pause switch. Pausing blocks new orders only: `cancel` and
/// `withdraw_proceeds` always work.
public fun configure<Base, Quote>(
    cap: &BookCap,
    book: &mut OrderBook<Base, Quote>,
    taker_fee_bps: u64,
    paused: bool,
) {
    assert!(cap.book == object::id(book), EWrongCap);
    assert!(taker_fee_bps <= MAX_TAKER_FEE_BPS, EInvalidConfig);
    book.taker_fee_bps = taker_fee_bps;
    book.paused = paused;
    event::emit(BookConfigured { book: object::id(book), taker_fee_bps, paused });
}

public fun withdraw_fees<Base, Quote>(
    cap: &BookCap,
    book: &mut OrderBook<Base, Quote>,
    ctx: &mut TxContext,
): (Coin<Base>, Coin<Quote>) {
    assert!(cap.book == object::id(book), EWrongCap);
    (
        coin::from_balance(book.base_fees.withdraw_all(), ctx),
        coin::from_balance(book.quote_fees.withdraw_all(), ctx),
    )
}

// === Trading ===

/// Buys up to `lots` at `tick` or better. `payment` must cover `lots` at `tick`. Returns bought
/// base (after the fee), unspent quote, and the id of the resting remainder (0 if none).
public fun place_bid<Base, Quote>(
    book: &mut OrderBook<Base, Quote>,
    payment: Coin<Quote>,
    tick: u64,
    lots: u64,
    mode: u8,
    max_matches: u64,
    ctx: &mut TxContext,
): (Coin<Base>, Coin<Quote>, u64) {
    let worst_cost = quote_amount(tick, book.tick_size, lots);
    let (base, quote, order_id) = book.place(
        balance::zero(),
        payment.into_balance(),
        true,
        worst_cost,
        tick,
        lots,
        mode,
        max_matches,
        ctx.sender(),
    );
    (coin::from_balance(base, ctx), coin::from_balance(quote, ctx), order_id)
}

/// Sells up to `lots` at `tick` or better. `payment` must cover the quantity. Returns unsold
/// base, received quote (after the fee), and the id of the resting remainder (0 if none).
public fun place_ask<Base, Quote>(
    book: &mut OrderBook<Base, Quote>,
    payment: Coin<Base>,
    tick: u64,
    lots: u64,
    mode: u8,
    max_matches: u64,
    ctx: &mut TxContext,
): (Coin<Base>, Coin<Quote>, u64) {
    // The quote side must fit in u64 too, or the order could never trade.
    let _ = quote_amount(tick, book.tick_size, lots);
    let cost = base_amount(book.lot_size, lots);
    let (base, quote, order_id) = book.place(
        payment.into_balance(),
        balance::zero(),
        false,
        cost,
        tick,
        lots,
        mode,
        max_matches,
        ctx.sender(),
    );
    (coin::from_balance(base, ctx), coin::from_balance(quote, ctx), order_id)
}

/// Removes the sender's resting order and returns what it still holds.
public fun cancel<Base, Quote>(
    book: &mut OrderBook<Base, Quote>,
    order_id: u64,
    ctx: &mut TxContext,
): (Coin<Base>, Coin<Quote>) {
    assert!(book.orders.contains(order_id), EOrderNotFound);
    assert!(book.orders[order_id].owner == ctx.sender(), ENotOwner);
    let (base, quote) = book.remove_order(order_id, false);
    (coin::from_balance(base, ctx), coin::from_balance(quote, ctx))
}

/// Collects everything the sender's resting orders have earned.
public fun withdraw_proceeds<Base, Quote>(
    book: &mut OrderBook<Base, Quote>,
    ctx: &mut TxContext,
): (Coin<Base>, Coin<Quote>) {
    assert!(book.proceeds.contains(ctx.sender()), ENoProceeds);
    let Proceeds { base, quote } = book.proceeds.remove(ctx.sender());
    (coin::from_balance(base, ctx), coin::from_balance(quote, ctx))
}

// === View functions ===

/// Quote units for `lots` at `tick`. Aborts if it doesn't fit in u64.
public fun quote_amount(tick: u64, tick_size: u64, lots: u64): u64 {
    // At most 2^192, so the u256 product can't overflow.
    let amount = (tick as u256) * (tick_size as u256) * (lots as u256);
    assert!(amount <= std::u64::max_value!() as u256, EOverflow);
    amount as u64
}

/// Base units for `lots`. Aborts if it doesn't fit in u64.
public fun base_amount(lot_size: u64, lots: u64): u64 {
    let amount = (lot_size as u128) * (lots as u128);
    assert!(amount <= std::u64::max_value!() as u128, EOverflow);
    amount as u64
}

/// `ceil(amount * fee_bps / 10_000)`. Never exceeds `amount` for `fee_bps ≤ 10_000`.
public fun fee_amount(amount: u64, fee_bps: u64): u64 {
    let product = (amount as u128) * (fee_bps as u128);
    ((product + (BPS as u128) - 1) / (BPS as u128)) as u64
}

public fun best_bid<Base, Quote>(self: &OrderBook<Base, Quote>): Option<u64> {
    if (self.bids.ticks.is_empty()) option::none() else option::some(self.bids.ticks.highest())
}

public fun best_ask<Base, Quote>(self: &OrderBook<Base, Quote>): Option<u64> {
    if (self.asks.ticks.is_empty()) option::none() else option::some(self.asks.ticks.lowest())
}

/// Total resting lots at a price.
public fun depth<Base, Quote>(self: &OrderBook<Base, Quote>, is_bid: bool, tick: u64): u64 {
    let side = if (is_bid) &self.bids else &self.asks;
    if (side.levels.contains(tick)) side.levels[tick].lots else 0
}

public fun has_order<Base, Quote>(self: &OrderBook<Base, Quote>, order_id: u64): bool {
    self.orders.contains(order_id)
}

/// Owner, side, tick and remaining lots of a resting order.
public fun order_info<Base, Quote>(
    self: &OrderBook<Base, Quote>,
    order_id: u64,
): (address, bool, u64, u64) {
    assert!(self.orders.contains(order_id), EOrderNotFound);
    let order = &self.orders[order_id];
    (order.owner, order.is_bid, order.tick, order.lots)
}

/// Uncollected base and quote of `owner`.
public fun proceeds_of<Base, Quote>(self: &OrderBook<Base, Quote>, owner: address): (u64, u64) {
    if (!self.proceeds.contains(owner)) return (0, 0);
    let proceeds = &self.proceeds[owner];
    (proceeds.base.value(), proceeds.quote.value())
}

public fun fees<Base, Quote>(self: &OrderBook<Base, Quote>): (u64, u64) {
    (self.base_fees.value(), self.quote_fees.value())
}

public fun taker_fee_bps<Base, Quote>(self: &OrderBook<Base, Quote>): u64 { self.taker_fee_bps }

public fun is_paused<Base, Quote>(self: &OrderBook<Base, Quote>): bool { self.paused }

public fun good_till_cancelled(): u8 { GOOD_TILL_CANCELLED }

public fun immediate_or_cancel(): u8 { IMMEDIATE_OR_CANCEL }

public fun fill_or_kill(): u8 { FILL_OR_KILL }

public fun post_only(): u8 { POST_ONLY }

// === Private functions ===

/// Shared body of `place_bid` and `place_ask`. `base` and `quote` hold the taker's funds and
/// become its result.
fun place<Base, Quote>(
    book: &mut OrderBook<Base, Quote>,
    mut base: Balance<Base>,
    mut quote: Balance<Quote>,
    is_bid: bool,
    cost: u64,
    tick: u64,
    lots: u64,
    mode: u8,
    max_matches: u64,
    taker: address,
): (Balance<Base>, Balance<Quote>, u64) {
    assert!(!book.paused, EPaused);
    assert!(tick > 0 && tick <= tick_bitmap::max_tick(), EInvalidTick);
    assert!(lots >= book.min_lots, EQuantityTooSmall);
    assert!(mode <= POST_ONLY, EInvalidMode);
    assert!(max_matches > 0 && max_matches <= MAX_MATCHES, EInvalidMatchLimit);
    let provided = if (is_bid) quote.value() else base.value();
    assert!(provided >= cost, EInsufficientFunds);
    if (mode == POST_ONLY) assert!(!book.crosses(is_bid, tick), EWouldMatch);

    let mut remaining = lots;
    let mut matches = 0;
    let mut bought_base = balance::zero<Base>();
    let mut bought_quote = balance::zero<Quote>();
    while (remaining > 0 && matches < max_matches && book.crosses(is_bid, tick)) {
        matches = matches + 1;
        let maker_tick = if (is_bid) book.asks.ticks.lowest() else book.bids.ticks.highest();
        let maker_side = if (is_bid) &book.asks else &book.bids;
        let maker_id = maker_side.levels[maker_tick].head;
        let maker = &book.orders[maker_id];
        let maker_owner = maker.owner;
        if (maker_owner == taker) {
            // Self-trade prevention: the older order is cancelled, not traded.
            let (own_base, own_quote) = book.remove_order(maker_id, true);
            book.credit(taker, own_base, own_quote);
            continue
        };
        let traded = remaining.min(maker.lots);
        let traded_base = base_amount(book.lot_size, traded);
        let traded_quote = quote_amount(maker_tick, book.tick_size, traded);
        let (out_base, out_quote) = if (is_bid) (traded_base, 0) else (0, traded_quote);
        let (got_base, got_quote) = book.reduce_order(maker_id, traded, out_base, out_quote);
        bought_base.join(got_base);
        bought_quote.join(got_quote);
        let (paid_base, paid_quote) = if (is_bid) {
            (balance::zero(), quote.split(traded_quote))
        } else {
            (base.split(traded_base), balance::zero())
        };
        book.credit(maker_owner, paid_base, paid_quote);
        remaining = remaining - traded;
        event::emit(Trade {
            book: object::id(book),
            maker_order_id: maker_id,
            maker: maker_owner,
            taker,
            taker_is_bid: is_bid,
            tick: maker_tick,
            lots: traded,
        });
    };
    if (mode == FILL_OR_KILL) assert!(remaining == 0, ENotFilled);

    let rests = mode == GOOD_TILL_CANCELLED || mode == POST_ONLY;
    // If the match limit stopped a crossing order, resting it would leave a crossed book, so
    // the remainder goes back to the taker instead. The same applies to a remainder below the
    // minimum size, which keeps dust off the book.
    let order_id = if (rests && remaining >= book.min_lots && !book.crosses(is_bid, tick)) {
        let (locked_base, locked_quote) = if (is_bid) {
            (balance::zero(), quote.split(quote_amount(tick, book.tick_size, remaining)))
        } else {
            (base.split(base_amount(book.lot_size, remaining)), balance::zero())
        };
        book.rest(taker, is_bid, tick, remaining, locked_base, locked_quote)
    } else 0;

    book.charge_fee(&mut bought_base, &mut bought_quote, taker);
    base.join(bought_base);
    quote.join(bought_quote);
    (base, quote, order_id)
}

fun crosses<Base, Quote>(book: &OrderBook<Base, Quote>, is_bid: bool, tick: u64): bool {
    if (is_bid) {
        !book.asks.ticks.is_empty() && book.asks.ticks.lowest() <= tick
    } else {
        !book.bids.ticks.is_empty() && book.bids.ticks.highest() >= tick
    }
}

fun new_side(ctx: &mut TxContext): Side {
    Side { ticks: tick_bitmap::new(ctx), levels: table::new(ctx) }
}

fun side_mut<Base, Quote>(book: &mut OrderBook<Base, Quote>, is_bid: bool): &mut Side {
    if (is_bid) &mut book.bids else &mut book.asks
}

/// Appends an order to the back of its price level.
fun rest<Base, Quote>(
    book: &mut OrderBook<Base, Quote>,
    owner: address,
    is_bid: bool,
    tick: u64,
    lots: u64,
    base: Balance<Base>,
    quote: Balance<Quote>,
): u64 {
    let order_id = book.next_order_id;
    book.next_order_id = order_id + 1;
    let side = book.side_mut(is_bid);
    let prev = if (side.levels.contains(tick)) {
        let level = &mut side.levels[tick];
        let tail = level.tail;
        level.tail = order_id;
        level.lots = level.lots + lots;
        tail
    } else {
        side.levels.add(tick, Level { head: order_id, tail: order_id, lots });
        side.ticks.insert(tick);
        0
    };
    if (prev != 0) book.orders[prev].next = order_id;
    book.orders.add(
        order_id,
        RestingOrder { owner, is_bid, tick, lots, prev, next: 0, base, quote },
    );
    event::emit(OrderRested { book: object::id(book), order_id, owner, is_bid, tick, lots });
    order_id
}

/// Takes `lots` out of a resting order together with the given amounts, and deletes the order
/// once nothing remains.
fun reduce_order<Base, Quote>(
    book: &mut OrderBook<Base, Quote>,
    order_id: u64,
    lots: u64,
    base_out: u64,
    quote_out: u64,
): (Balance<Base>, Balance<Quote>) {
    let order = &mut book.orders[order_id];
    if (order.lots == lots) return book.unlink(order_id);
    order.lots = order.lots - lots;
    let base = order.base.split(base_out);
    let quote = order.quote.split(quote_out);
    let (is_bid, tick) = (order.is_bid, order.tick);
    let level = &mut book.side_mut(is_bid).levels[tick];
    level.lots = level.lots - lots;
    (base, quote)
}

/// Cancels a resting order and returns its funds.
fun remove_order<Base, Quote>(
    book: &mut OrderBook<Base, Quote>,
    order_id: u64,
    self_trade: bool,
): (Balance<Base>, Balance<Quote>) {
    let order = &book.orders[order_id];
    event::emit(OrderCancelled {
        book: object::id(book),
        order_id,
        owner: order.owner,
        lots: order.lots,
        self_trade,
    });
    book.unlink(order_id)
}

/// Deletes an order, repairs its level's queue, and returns the funds it held.
fun unlink<Base, Quote>(
    book: &mut OrderBook<Base, Quote>,
    order_id: u64,
): (Balance<Base>, Balance<Quote>) {
    let RestingOrder { owner: _, is_bid, tick, lots, prev, next, base, quote } =
        book.orders.remove(order_id);
    if (prev != 0) book.orders[prev].next = next;
    if (next != 0) book.orders[next].prev = prev;
    let side = book.side_mut(is_bid);
    let level = &mut side.levels[tick];
    level.lots = level.lots - lots;
    if (prev == 0) level.head = next;
    if (next == 0) level.tail = prev;
    if (level.head == 0) {
        side.levels.remove(tick);
        side.ticks.remove(tick);
    };
    (base, quote)
}

fun credit<Base, Quote>(
    book: &mut OrderBook<Base, Quote>,
    owner: address,
    base: Balance<Base>,
    quote: Balance<Quote>,
) {
    if (book.proceeds.contains(owner)) {
        let proceeds = &mut book.proceeds[owner];
        proceeds.base.join(base);
        proceeds.quote.join(quote);
    } else {
        book.proceeds.add(owner, Proceeds { base, quote });
    }
}

/// Takes the fee from what the taker bought. At most one of the two balances is non-zero.
fun charge_fee<Base, Quote>(
    book: &mut OrderBook<Base, Quote>,
    base: &mut Balance<Base>,
    quote: &mut Balance<Quote>,
    taker: address,
) {
    let base_fee = fee_amount(base.value(), book.taker_fee_bps);
    let quote_fee = fee_amount(quote.value(), book.taker_fee_bps);
    if (base_fee + quote_fee == 0) return;
    book.base_fees.join(base.split(base_fee));
    book.quote_fees.join(quote.split(quote_fee));
    event::emit(TakerFeePaid {
        book: object::id(book),
        taker,
        in_base: base_fee > 0,
        amount: base_fee + quote_fee,
    });
}

// === Test-only functions ===

/// Everything the book holds or owes, recomputed from its parts.
#[test_only]
public fun total_held<Base, Quote>(
    book: &OrderBook<Base, Quote>,
    owners: vector<address>,
): (u64, u64) {
    let (mut base, mut quote) = book.fees();
    owners.do!(|owner| {
        let (b, q) = book.proceeds_of(owner);
        base = base + b;
        quote = quote + q;
    });
    1u64.range_do!(book.next_order_id, |id| {
        if (book.orders.contains(id)) {
            base = base + book.orders[id].base.value();
            quote = quote + book.orders[id].quote.value();
        }
    });
    (base, quote)
}

/// Structural invariants: uncrossed, each level's queue is linked both ways, its lots add up,
/// and every order holds exactly what it needs to trade.
#[test_only]
public fun assert_well_formed<Base, Quote>(book: &OrderBook<Base, Quote>) {
    let (bid, ask) = (book.best_bid(), book.best_ask());
    if (bid.is_some() && ask.is_some()) assert!(*bid.borrow() < *ask.borrow());
    let mut counted = 0;
    1u64.range_do!(book.next_order_id, |id| {
        if (book.orders.contains(id)) {
            let order = &book.orders[id];
            let side = if (order.is_bid) &book.bids else &book.asks;
            assert!(side.ticks.contains(order.tick) && order.lots > 0);
            if (order.is_bid) {
                assert!(order.base.value() == 0);
                assert!(order.quote.value() == quote_amount(order.tick, book.tick_size, order.lots));
            } else {
                assert!(order.quote.value() == 0);
                assert!(order.base.value() == base_amount(book.lot_size, order.lots));
            };
            // Walk each level once, from its head.
            if (order.prev == 0) {
                let level = &side.levels[order.tick];
                assert!(level.head == id);
                let (mut cursor, mut last, mut lots) = (id, 0, 0);
                while (cursor != 0) {
                    let node = &book.orders[cursor];
                    assert!(node.prev == last && node.tick == order.tick && cursor > last);
                    assert!(node.is_bid == order.is_bid);
                    lots = lots + node.lots;
                    counted = counted + 1;
                    last = cursor;
                    cursor = node.next;
                };
                assert!(level.tail == last && level.lots == lots);
            }
        }
    });
    assert!(counted == book.orders.length());
}
