/// Exit paths of an unclaimed intent: who may use them, when, and that they leave nothing behind.
module hypermesh_specs::escrow_specs;

use hypermesh::intent_escrow::{Self, Intent};
use sui::clock::Clock;

#[mode(spec), ext(spec_only)]
use prover::ghost;
#[mode(spec), ext(spec_only)]
use prover::prover::{clone, ensures};
#[mode(spec), ext(spec_only)]
use specs::transfer_spec::{SpecTransferAddress, SpecTransferAddressExists};

/// INV-2/INV-3: a successful refund implies Open and past the deadline; it ends in Refunded
/// with nothing escrowed.
#[mode(spec), ext(spec(prove, ignore_abort, target = hypermesh::intent_escrow::refund))]
fun refund_spec<T, S>(intent: &mut Intent<T, S>, clock: &Clock, ctx: &mut TxContext) {
    // Written by the prover's model of `transfer`.
    ghost::declare_global_mut<SpecTransferAddress, address>();
    ghost::declare_global_mut<SpecTransferAddressExists, bool>();
    let old = clone!(intent);
    intent_escrow::refund(intent, clock, ctx);
    ensures(old.status() == 0);
    ensures(clock.timestamp_ms() / 1000 > old.fill_deadline());
    ensures(intent.status() == 3);
    ensures(intent.escrowed() == 0);
}

/// Only the order's user can cancel, only while Open, and nothing stays escrowed.
#[mode(spec), ext(spec(prove, ignore_abort, target = hypermesh::intent_escrow::cancel))]
fun cancel_spec<T, S>(intent: &mut Intent<T, S>, ctx: &mut TxContext) {
    // Written by the prover's model of `transfer`.
    ghost::declare_global_mut<SpecTransferAddress, address>();
    ghost::declare_global_mut<SpecTransferAddressExists, bool>();
    let old = clone!(intent);
    let sender = ctx.sender();
    intent_escrow::cancel(intent, ctx);
    ensures(old.status() == 0);
    ensures(old.user() == sender);
    ensures(intent.status() == 4);
    ensures(intent.escrowed() == 0);
}
