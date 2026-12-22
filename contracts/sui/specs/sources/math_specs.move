/// Arithmetic and rule functions, specified over unbounded integers.
module hypermesh_specs::math_specs;

use hypermesh::attestation;
use hypermesh::intent_escrow;
use hypermesh::orderbook;

#[mode(spec), ext(spec_only)]
use prover::prover::{asserts, ensures, requires};

/// Aborts exactly when the product doesn't fit in u64; otherwise it is exact.
#[mode(spec), ext(spec(prove, target = hypermesh::orderbook::quote_amount))]
fun quote_amount_spec(tick: u64, tick_size: u64, lots: u64): u64 {
    let exact = tick.to_int().mul(tick_size.to_int()).mul(lots.to_int());
    asserts(exact.lte(std::u64::max_value!().to_int()));
    let result = orderbook::quote_amount(tick, tick_size, lots);
    ensures(result.to_int() == exact);
    result
}

#[mode(spec), ext(spec(prove, target = hypermesh::orderbook::base_amount))]
fun base_amount_spec(lot_size: u64, lots: u64): u64 {
    let exact = lot_size.to_int().mul(lots.to_int());
    asserts(exact.lte(std::u64::max_value!().to_int()));
    let result = orderbook::base_amount(lot_size, lots);
    ensures(result.to_int() == exact);
    result
}

/// The fee is the exact ceiling, never aborts, and never exceeds the amount it is taken from.
#[mode(spec), ext(spec(prove, target = hypermesh::orderbook::fee_amount))]
fun fee_amount_spec(amount: u64, fee_bps: u64): u64 {
    requires(fee_bps <= 10_000);
    let result = orderbook::fee_amount(amount, fee_bps);
    let product = amount.to_int().mul(fee_bps.to_int());
    let bps = 10_000u64.to_int();
    ensures(result.to_int().mul(bps).gte(product));
    ensures(result.to_int().mul(bps).lt(product.add(bps)));
    ensures(result <= amount);
    result
}

/// Any two quorums of an accepted threshold overlap, so two conflicting fills can't both be
/// attested without a member signing both.
#[mode(spec), ext(spec(prove, target = hypermesh::attestation::is_strict_majority))]
fun is_strict_majority_spec(threshold: u64, n: u64): bool {
    let result = attestation::is_strict_majority(threshold, n);
    let doubled = threshold.to_int().add(threshold.to_int());
    ensures(result == (threshold <= n && doubled.gt(n.to_int())));
    result
}

/// No abort for any input, and exactly the documented window.
#[mode(spec), ext(spec(prove, target = hypermesh::intent_escrow::valid_fill_deadline))]
fun valid_fill_deadline_spec(now: u64, open_deadline: u64, fill_deadline: u64): bool {
    let result = intent_escrow::valid_fill_deadline(now, open_deadline, fill_deadline);
    let latest = now.to_int().add(604_800u64.to_int());
    ensures(
        result == (
            fill_deadline > now
                && fill_deadline.to_int().lte(latest)
                && open_deadline <= fill_deadline
        ),
    );
    result
}
