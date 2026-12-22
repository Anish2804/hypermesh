#[test_only]
module hypermesh::intent_escrow_tests;

use hypermesh::attestation;
use hypermesh::fixture::{
    Self, World, USDC, STAKE, OTHER, filled, sign, solver, solver2, stranger, user, amount,
    min_out, min_stake, bond, grace, rotation_delay, t0, destination, output_token, recipient,
    signers,
};
use hypermesh::intent_escrow::{Self, AdminCap, SetupCap};
use sui::hash;
use sui::test_scenario as ts;

const OPEN: u8 = 0;
const CLAIMED: u8 = 1;
const SETTLED: u8 = 2;
const REFUNDED: u8 = 3;
const CANCELLED: u8 = 4;
const QUORUM: vector<u64> = vector[0, 2, 4];

fun assert_state(w: &mut World, id: vector<u8>, status: u8, escrowed: u64, bonded: u64) {
    let (s, e, b) = w.intent_state(id);
    assert!(s == status && e == escrowed && b == bonded);
}

// === Setup ===

#[test]
fun setup_state_and_views() {
    let mut w = fixture::new();
    let id = w.open(1);
    w.scenario().next_tx(user());
    assert!(!ts::has_most_recent_for_address<SetupCap>(fixture::admin()));
    let escrow = w.take_escrow();
    assert!(escrow.origin_domain() == 2001 && escrow.epoch() == 1 && !escrow.is_paused());
    assert!(escrow.committee() == attestation::new_committee(signers(), 3));
    assert!(!escrow.has_pending_committee());
    assert!(escrow.is_token_enabled<USDC, STAKE>() && !escrow.is_token_enabled<OTHER, STAKE>());
    assert!(escrow.is_domain_supported(destination()) && !escrow.is_domain_supported(1002));
    let address = escrow.intent_address(id);
    ts::return_shared(escrow);
    w.scenario().next_tx(user());
    let intent = w.take_intent(id);
    assert!(intent.intent_id() == id && intent.intent_solver() == @0x0);
    assert!(object::id_address(&intent) == address);
    assert!(intent.user() == user() && intent.fill_deadline() == t0() + 3600);
    let order = intent.order();
    ts::return_shared(intent);
    // Anyone can recompute the id from the stored order.
    w.scenario().next_tx(user());
    let escrow = w.take_escrow();
    let recomputed = intent_escrow::compute_intent_id(
        escrow.origin_domain(), object::id_address(&escrow), &order,
    );
    assert!(recomputed == id);
    ts::return_shared(escrow);
    w.end();
}

fun setup_with(origin: u64, rotation: u64, grace: u64) {
    let mut w = fixture::published();
    w.setup_with(origin, rotation, grace, min_stake(), bond(), 0);
    w.end();
}

#[test]
fun setup_accepts_lower_bounds() { setup_with(1, 3600, 600) }

#[test]
fun setup_accepts_upper_bounds() { setup_with(1, 30 * 24 * 3600, 7 * 24 * 3600) }

#[test, expected_failure(abort_code = intent_escrow::EInvalidConfig)]
fun setup_rejects_zero_domain() { setup_with(0, 3600, 600) }

#[test, expected_failure(abort_code = intent_escrow::EInvalidConfig)]
fun setup_rejects_short_rotation() { setup_with(1, 3599, 600) }

#[test, expected_failure(abort_code = intent_escrow::EInvalidConfig)]
fun setup_rejects_long_rotation() { setup_with(1, 30 * 24 * 3600 + 1, 600) }

#[test, expected_failure(abort_code = intent_escrow::EInvalidConfig)]
fun setup_rejects_short_grace() { setup_with(1, 3600, 599) }

#[test, expected_failure(abort_code = intent_escrow::EInvalidConfig)]
fun setup_rejects_long_grace() { setup_with(1, 3600, 7 * 24 * 3600 + 1) }

#[test, expected_failure(abort_code = intent_escrow::EInvalidConfig)]
fun domain_zero_rejected() {
    let mut w = fixture::new();
    w.as_admin!(|cap, escrow| intent_escrow::set_destination_domain(cap, escrow, 0, true));
    w.end();
}

/// Only the publisher holds the one-time setup capability.
#[test, expected_failure(abort_code = ts::EEmptyInventory)]
fun stranger_has_no_setup_cap() {
    let mut w = fixture::published();
    w.scenario().next_tx(stranger());
    let cap = w.scenario().take_from_sender<SetupCap>();
    transfer::public_transfer(cap, stranger());
    w.end();
}

#[test, expected_failure(abort_code = ts::EEmptyInventory)]
fun stranger_has_no_admin_cap() {
    let mut w = fixture::new();
    w.scenario().next_tx(stranger());
    let cap = w.scenario().take_from_sender<AdminCap>();
    transfer::public_transfer(cap, stranger());
    w.end();
}

/// The token id convention EVM and Solana orders must use for Sui output tokens.
#[test]
fun token_id_is_keccak_of_canonical_type() {
    assert!(
        intent_escrow::token_id<sui::sui::SUI>() == hash::keccak256(
            &b"0000000000000000000000000000000000000000000000000000000000000002::sui::SUI",
        ),
    );
}

// === Open ===

#[test]
fun open_escrows_and_ids_are_unique_per_nonce() {
    let mut w = fixture::new();
    let first = w.open(1);
    let second = w.open(2);
    assert!(first != second);
    w.assert_state(first, OPEN, amount(), 0);
    w.assert_state(second, OPEN, amount(), 0);
    w.end();
}

#[test, expected_failure(abort_code = intent_escrow::EIntentExists)]
fun open_rejects_same_order_twice() {
    let mut w = fixture::new();
    w.open(1);
    w.open(1);
    w.end();
}

/// A finished intent's id stays used, so its attestations can never apply again.
#[test, expected_failure(abort_code = intent_escrow::EIntentExists)]
fun open_rejects_reopening_after_cancel() {
    let mut w = fixture::new();
    let id = w.open(1);
    w.cancel(user(), id);
    w.open(1);
    w.end();
}

#[test, expected_failure(abort_code = intent_escrow::EPaused)]
fun open_rejects_when_paused() {
    let mut w = fixture::new();
    w.as_admin!(|cap, escrow| intent_escrow::set_paused(cap, escrow, true));
    w.open(1);
    w.end();
}

#[test, expected_failure(abort_code = intent_escrow::ETokenNotAllowed)]
fun open_rejects_unknown_token() {
    let mut w = fixture::new();
    w.open_absolute<OTHER>(
        1, destination(), output_token(), 1, recipient(), @0x0, 1, t0(), t0() + 1,
    );
    w.end();
}

#[test, expected_failure(abort_code = intent_escrow::ETokenNotAllowed)]
fun open_rejects_disabled_token() {
    let mut w = fixture::new();
    w.as_admin!(|cap, escrow| intent_escrow::set_input_token<USDC, STAKE>(cap, escrow, false));
    w.open(1);
    w.end();
}

fun open_with(
    amount: u64,
    destination: u64,
    output_token: vector<u8>,
    min_out: u64,
    recipient: vector<u8>,
    open_deadline: u64,
    fill_deadline: u64,
) {
    let mut w = fixture::new();
    w.open_absolute<USDC>(
        amount, destination, output_token, min_out, recipient, @0x0, 1, open_deadline,
        fill_deadline,
    );
    w.end();
}

#[test, expected_failure(abort_code = intent_escrow::EDomainNotSupported)]
fun open_rejects_unsupported_domain() {
    open_with(1, 1002, output_token(), 1, recipient(), t0(), t0() + 1)
}

#[test, expected_failure(abort_code = intent_escrow::EZeroAmount)]
fun open_rejects_zero_input() {
    open_with(0, destination(), output_token(), 1, recipient(), t0(), t0() + 1)
}

#[test, expected_failure(abort_code = intent_escrow::EZeroAmount)]
fun open_rejects_zero_min_output() {
    open_with(1, destination(), output_token(), 0, recipient(), t0(), t0() + 1)
}

#[test, expected_failure(abort_code = intent_escrow::EInvalidDestination)]
fun open_rejects_zero_output_token() {
    open_with(1, destination(), filled(0), 1, recipient(), t0(), t0() + 1)
}

#[test, expected_failure(abort_code = intent_escrow::EInvalidDestination)]
fun open_rejects_zero_recipient() {
    open_with(1, destination(), output_token(), 1, filled(0), t0(), t0() + 1)
}

#[test, expected_failure(abort_code = intent_escrow::EInvalidDestination)]
fun open_rejects_short_recipient() {
    open_with(1, destination(), output_token(), 1, vector[1], t0(), t0() + 1)
}

#[test, expected_failure(abort_code = intent_escrow::EOpenDeadlinePassed)]
fun open_rejects_after_open_deadline() {
    open_with(1, destination(), output_token(), 1, recipient(), t0() - 1, t0() + 1)
}

#[test]
fun open_accepts_shortest_window() {
    open_with(1, destination(), output_token(), 1, recipient(), t0(), t0() + 1)
}

#[test]
fun open_accepts_longest_window() {
    let week = 7 * 24 * 3600;
    open_with(1, destination(), output_token(), 1, recipient(), t0() + week, t0() + week);
}

#[test, expected_failure(abort_code = intent_escrow::EInvalidFillDeadline)]
fun open_rejects_fill_deadline_now() {
    open_with(1, destination(), output_token(), 1, recipient(), t0(), t0())
}

#[test, expected_failure(abort_code = intent_escrow::EInvalidFillDeadline)]
fun open_rejects_far_fill_deadline() {
    open_with(1, destination(), output_token(), 1, recipient(), t0(), t0() + 7 * 24 * 3600 + 1)
}

#[test, expected_failure(abort_code = intent_escrow::EInvalidFillDeadline)]
fun open_rejects_open_after_fill_deadline() {
    open_with(1, destination(), output_token(), 1, recipient(), t0() + 11, t0() + 10)
}

// === Claim ===

#[test]
fun claim_locks_bond() {
    let mut w = fixture::new();
    let id = w.open(1);
    w.set_time(t0() + 3600); // last allowed second
    w.claim(solver(), id);
    w.assert_state(id, CLAIMED, amount(), bond());
    let (free, locked, _) = w.stake_state(solver());
    assert!(free == min_stake() - bond() && locked == bond());
    w.end();
}

#[test, expected_failure(abort_code = intent_escrow::EPaused)]
fun claim_rejects_when_paused() {
    let mut w = fixture::new();
    let id = w.open(1);
    w.as_admin!(|cap, escrow| intent_escrow::set_paused(cap, escrow, true));
    w.claim(solver(), id);
    w.end();
}

#[test, expected_failure(abort_code = intent_escrow::EInvalidStatus)]
fun claim_rejects_second_claim() {
    let mut w = fixture::new();
    w.register(solver2(), min_stake());
    let id = w.open(1);
    w.claim(solver(), id);
    w.claim(solver2(), id);
    w.end();
}

#[test, expected_failure(abort_code = intent_escrow::EFillDeadlinePassed)]
fun claim_rejects_after_deadline() {
    let mut w = fixture::new();
    let id = w.open(1);
    w.set_time(t0() + 3601);
    w.claim(solver(), id);
    w.end();
}

fun open_exclusive(w: &mut World): vector<u8> {
    w.open_custom(
        amount(), destination(), output_token(), min_out(), recipient(), solver2(), 1, 600, 3600,
    )
}

#[test]
fun claim_exclusive_solver() {
    let mut w = fixture::new();
    w.register(solver2(), min_stake());
    let id = w.open_exclusive();
    w.claim(solver2(), id);
    w.end();
}

#[test, expected_failure(abort_code = intent_escrow::ENotExclusiveSolver)]
fun claim_rejects_other_solver_when_exclusive() {
    let mut w = fixture::new();
    let id = w.open_exclusive();
    w.claim(solver(), id);
    w.end();
}

/// Nobody can bond with someone else's stake.
#[test, expected_failure(abort_code = hypermesh::solver_registry::ENotSolver)]
fun claim_rejects_foreign_account() {
    let mut w = fixture::new();
    let id = w.open(1);
    w.claim_with(stranger(), solver(), id);
    w.end();
}

#[test, expected_failure(abort_code = hypermesh::solver_registry::EStakeBelowMinimum)]
fun claim_rejects_stake_below_minimum() {
    let mut w = fixture::new();
    let id = w.open(1);
    w.request_withdrawal(solver(), solver(), 1);
    w.claim(solver(), id);
    w.end();
}

#[test, expected_failure(abort_code = hypermesh::solver_registry::EInsufficientFreeStake)]
fun claim_rejects_when_all_stake_is_bonded() {
    let mut w = fixture::new();
    (min_stake() / bond() + 1).do!(|i| {
        let id = w.open(i);
        w.claim(solver(), id);
    });
    w.end();
}

// === Settle ===

#[test]
fun settle_pays_solver_and_releases_bond() {
    let mut w = fixture::new();
    let id = w.open(1);
    w.claim(solver(), id);
    let fill = w.good_fill(id);
    w.settle(solver(), id, fill, sign(&fill, QUORUM));
    w.assert_state(id, SETTLED, 0, 0);
    assert!(w.collect<USDC>(solver()) == amount());
    assert!(w.collect<USDC>(user()) == 0);
    let (free, locked, _) = w.stake_state(solver());
    assert!(free == min_stake() && locked == 0);
    w.scenario().next_tx(user());
    let account = w.take_account(solver());
    assert!(account.successful_fills() == 1 && account.slashes() == 0);
    ts::return_shared(account);
    w.end();
}

/// A timely fill still settles during the grace period, up to the refund.
#[test]
fun settle_works_after_deadline() {
    let mut w = fixture::new();
    let id = w.open(1);
    w.claim(solver(), id);
    w.set_time(t0() + 3600 + grace());
    let fill = w.fill(
        id, destination(), output_token(), min_out() + 5, recipient(), solver(), t0() + 3600,
    );
    w.settle(solver(), id, fill, sign(&fill, QUORUM));
    w.end();
}

#[test, expected_failure(abort_code = intent_escrow::EInvalidStatus)]
fun settle_rejects_unclaimed() {
    let mut w = fixture::new();
    let id = w.open(1);
    let fill = w.good_fill(id);
    w.settle(solver(), id, fill, sign(&fill, QUORUM));
    w.end();
}

/// INV-2: the same attestation can't pay twice.
#[test, expected_failure(abort_code = intent_escrow::EInvalidStatus)]
fun settle_rejects_duplicate() {
    let mut w = fixture::new();
    let id = w.open(1);
    w.claim(solver(), id);
    let fill = w.good_fill(id);
    w.settle(solver(), id, fill, sign(&fill, QUORUM));
    w.settle(solver(), id, fill, sign(&fill, QUORUM));
    w.end();
}

fun settle_members(members: vector<u64>) {
    let mut w = fixture::new();
    let id = w.open(1);
    w.claim(solver(), id);
    let fill = w.good_fill(id);
    w.settle(solver(), id, fill, sign(&fill, members));
    w.end();
}

/// INV-7: a compromised minority can't settle.
#[test, expected_failure(abort_code = attestation::EInsufficientSignatures)]
fun settle_rejects_minority() { settle_members(vector[0, 1]) }

/// INV-4: an attestation for another intent of the same solver doesn't transfer.
#[test, expected_failure(abort_code = intent_escrow::EWrongAttestationTarget)]
fun settle_rejects_replay_from_another_intent() {
    let mut w = fixture::new();
    let first = w.open(1);
    let second = w.open(2);
    w.claim(solver(), first);
    w.claim(solver(), second);
    let fill = w.good_fill(first);
    w.settle(solver(), second, fill, sign(&fill, QUORUM));
    w.end();
}

#[test, expected_failure(abort_code = intent_escrow::EWrongAttestationTarget)]
fun settle_rejects_another_solvers_fill() {
    let mut w = fixture::new();
    let id = w.open(1);
    w.claim(solver(), id);
    let fill = w.fill(
        id, destination(), output_token(), min_out(), recipient(), solver2(), t0(),
    );
    w.settle(solver(), id, fill, sign(&fill, QUORUM));
    w.end();
}

#[test, expected_failure(abort_code = intent_escrow::EWrongAttestationTarget)]
fun settle_rejects_another_escrow() {
    let mut w = fixture::new();
    let id = w.open(1);
    w.claim(solver(), id);
    let fill = attestation::new_fill(
        id, @0xE5C, destination(), filled(1), output_token(), min_out(), recipient(), solver(),
        t0(),
    );
    w.settle(solver(), id, fill, sign(&fill, QUORUM));
    w.end();
}

/// INV-4: signatures made for another origin chain recover to unknown signers.
#[test, expected_failure(abort_code = attestation::EUnknownSigner)]
fun settle_rejects_another_origin_domain() {
    let mut w = fixture::new();
    let id = w.open(1);
    w.claim(solver(), id);
    let fill = w.good_fill(id);
    let message = attestation::fill_message(1001, &fill);
    w.settle(solver(), id, fill, fixture::sign_message(&message, QUORUM));
    w.end();
}

/// Fills that break exactly one term of the default order.
fun bad_fill(w: &mut World, id: vector<u8>, term: u64): attestation::Fill {
    w.fill(
        id,
        if (term == 0) destination() + 1 else destination(),
        if (term == 1) filled(9) else output_token(),
        if (term == 2) min_out() - 1 else min_out(),
        if (term == 3) filled(9) else recipient(),
        solver(),
        if (term == 4) t0() + 3601 else t0() + 3600,
    )
}

fun settle_bad(term: u64) {
    let mut w = fixture::new();
    let id = w.open(1);
    w.claim(solver(), id);
    let fill = w.bad_fill(id, term);
    w.settle(solver(), id, fill, sign(&fill, QUORUM));
    w.end();
}

#[test, expected_failure(abort_code = intent_escrow::EFillMismatch)]
fun settle_rejects_wrong_domain() { settle_bad(0) }

#[test, expected_failure(abort_code = intent_escrow::EFillMismatch)]
fun settle_rejects_wrong_token() { settle_bad(1) }

#[test, expected_failure(abort_code = intent_escrow::EFillMismatch)]
fun settle_rejects_short_output() { settle_bad(2) }

#[test, expected_failure(abort_code = intent_escrow::EFillMismatch)]
fun settle_rejects_wrong_recipient() { settle_bad(3) }

#[test, expected_failure(abort_code = intent_escrow::EFillMismatch)]
fun settle_rejects_late_fill() { settle_bad(4) }

// === Invalid fill reports ===

#[test]
fun report_refunds_and_slashes_for_every_term() {
    let mut w = fixture::new();
    5u64.do!(|term| {
        let id = w.open(term);
        w.claim(solver(), id);
        let fill = w.bad_fill(id, term);
        w.report(solver(), id, fill, sign(&fill, QUORUM));
        w.assert_state(id, REFUNDED, 0, 0);
        assert!(w.collect<USDC>(user()) == amount());
        assert!(w.collect<STAKE>(user()) == bond());
        // Top up so the solver stays above the minimum.
        w.add_stake(solver(), solver(), bond());
    });
    w.scenario().next_tx(user());
    let account = w.take_account(solver());
    assert!(account.slashes() == 5 && account.successful_fills() == 0 && account.locked() == 0);
    assert!(account.stake() == min_stake());
    ts::return_shared(account);
    w.end();
}

#[test, expected_failure(abort_code = intent_escrow::EFillMatchesOrder)]
fun report_rejects_good_fill() {
    let mut w = fixture::new();
    let id = w.open(1);
    w.claim(solver(), id);
    let fill = w.good_fill(id);
    w.report(solver(), id, fill, sign(&fill, QUORUM));
    w.end();
}

#[test, expected_failure(abort_code = attestation::EInsufficientSignatures)]
fun report_rejects_minority() {
    let mut w = fixture::new();
    let id = w.open(1);
    w.claim(solver(), id);
    let fill = w.bad_fill(id, 2);
    w.report(solver(), id, fill, sign(&fill, vector[0, 1]));
    w.end();
}

#[test, expected_failure(abort_code = intent_escrow::EInvalidStatus)]
fun report_rejects_unclaimed() {
    let mut w = fixture::new();
    let id = w.open(1);
    let fill = w.bad_fill(id, 2);
    w.report(solver(), id, fill, sign(&fill, QUORUM));
    w.end();
}

// === Refund and cancel ===

#[test]
fun refund_after_deadline() {
    let mut w = fixture::new();
    let id = w.open(1);
    w.set_time(t0() + 3601);
    w.refund(id);
    w.assert_state(id, REFUNDED, 0, 0);
    assert!(w.collect<USDC>(user()) == amount());
    w.end();
}

#[test, expected_failure(abort_code = intent_escrow::ERefundNotYetAvailable)]
fun refund_rejects_at_deadline() {
    let mut w = fixture::new();
    let id = w.open(1);
    w.set_time(t0() + 3600);
    w.refund(id);
    w.end();
}

#[test, expected_failure(abort_code = intent_escrow::EInvalidStatus)]
fun refund_rejects_claimed() {
    let mut w = fixture::new();
    let id = w.open(1);
    w.claim(solver(), id);
    w.set_time(t0() + 1_000_000);
    w.refund(id);
    w.end();
}

#[test]
fun refund_claimed_slashes_to_user() {
    let mut w = fixture::new();
    let id = w.open(1);
    w.claim(solver(), id);
    w.set_time(t0() + 3600 + grace() + 1);
    w.refund_claimed(solver(), id);
    w.assert_state(id, REFUNDED, 0, 0);
    assert!(w.collect<USDC>(user()) == amount() && w.collect<STAKE>(user()) == bond());
    let (free, locked, _) = w.stake_state(solver());
    assert!(free == min_stake() - bond() && locked == 0);
    w.end();
}

#[test, expected_failure(abort_code = intent_escrow::ERefundNotYetAvailable)]
fun refund_claimed_rejects_during_grace() {
    let mut w = fixture::new();
    let id = w.open(1);
    w.claim(solver(), id);
    w.set_time(t0() + 3600 + grace());
    w.refund_claimed(solver(), id);
    w.end();
}

#[test, expected_failure(abort_code = intent_escrow::EInvalidStatus)]
fun refund_claimed_rejects_open() {
    let mut w = fixture::new();
    let id = w.open(1);
    w.set_time(t0() + 1_000_000);
    w.refund_claimed(solver(), id);
    w.end();
}

/// The bond can only be slashed against the account it came from.
#[test, expected_failure(abort_code = hypermesh::solver_registry::EWrongAccount)]
fun refund_claimed_rejects_another_solvers_account() {
    let mut w = fixture::new();
    w.register(solver2(), min_stake());
    let id = w.open(1);
    w.claim(solver(), id);
    w.set_time(t0() + 1_000_000);
    w.refund_claimed(solver2(), id);
    w.end();
}

#[test]
fun cancel_returns_funds() {
    let mut w = fixture::new();
    let id = w.open(1);
    w.cancel(user(), id);
    w.assert_state(id, CANCELLED, 0, 0);
    assert!(w.collect<USDC>(user()) == amount());
    w.end();
}

#[test, expected_failure(abort_code = intent_escrow::ENotUser)]
fun cancel_rejects_stranger() {
    let mut w = fixture::new();
    let id = w.open(1);
    w.cancel(stranger(), id);
    w.end();
}

#[test, expected_failure(abort_code = intent_escrow::EInvalidStatus)]
fun cancel_rejects_claimed() {
    let mut w = fixture::new();
    let id = w.open(1);
    w.claim(solver(), id);
    w.cancel(user(), id);
    w.end();
}

#[test]
fun pause_never_blocks_exits() {
    let mut w = fixture::new();
    let ids = vector::tabulate!(5, |i| w.open(i));
    w.claim(solver(), ids[0]);
    w.claim(solver(), ids[1]);
    w.claim(solver(), ids[2]);
    w.as_admin!(|cap, escrow| {
        intent_escrow::set_paused(cap, escrow, true);
        intent_escrow::set_input_token<USDC, STAKE>(cap, escrow, false);
        intent_escrow::set_destination_domain(cap, escrow, destination(), false);
    });
    let fill = w.good_fill(ids[0]);
    w.settle(solver(), ids[0], fill, sign(&fill, QUORUM));
    let fill = w.bad_fill(ids[1], 2);
    w.report(solver(), ids[1], fill, sign(&fill, QUORUM));
    w.cancel(user(), ids[3]);
    w.set_time(t0() + 1_000_000);
    w.refund_claimed(solver(), ids[2]);
    w.refund(ids[4]);
    w.end();
}

// === Committee rotation ===

/// Proposes members 0 and 1 (2-of-2) and waits `wait` seconds.
fun rotate_and_wait(w: &mut World, wait: u64) {
    w.set_time(t0() + 100);
    let all = signers();
    w.propose(vector[all[0], all[1]], 2);
    w.set_time(t0() + 100 + wait);
}

fun propose(w: &mut World, members: vector<vector<u8>>, threshold: u64) {
    w.scenario().next_tx(fixture::admin());
    let cap = w.scenario().take_from_sender<AdminCap>();
    let mut escrow = w.take_escrow();
    intent_escrow::propose_committee(&cap, &mut escrow, members, threshold, w.clock());
    assert!(escrow.has_pending_committee());
    ts::return_shared(escrow);
    w.scenario().return_to_sender(cap);
}

fun execute(w: &mut World) {
    w.scenario().next_tx(stranger());
    let mut escrow = w.take_escrow();
    escrow.execute_committee(w.clock());
    ts::return_shared(escrow);
}

#[test]
fun rotation_applies_after_timelock() {
    let mut w = fixture::new();
    let id = w.open_custom(
        amount(), destination(), output_token(), min_out(), recipient(), @0x0, 1, 600,
        7 * 24 * 3600,
    );
    w.claim(solver(), id);
    w.rotate_and_wait(rotation_delay());
    w.execute();
    w.scenario().next_tx(user());
    let escrow = w.take_escrow();
    assert!(escrow.epoch() == 2 && !escrow.has_pending_committee());
    assert!(escrow.committee().threshold() == 2);
    ts::return_shared(escrow);
    // The new 2-of-2 committee attests from now on.
    let fill = w.good_fill(id);
    w.settle(solver(), id, fill, sign(&fill, vector[0, 1]));
    w.end();
}

#[test, expected_failure(abort_code = attestation::EUnknownSigner)]
fun rotation_retires_old_members() {
    let mut w = fixture::new();
    let id = w.open(1);
    w.claim(solver(), id);
    w.rotate_and_wait(rotation_delay());
    w.execute();
    let fill = w.good_fill(id);
    w.settle(solver(), id, fill, sign(&fill, vector[2, 3, 4]));
    w.end();
}

#[test, expected_failure(abort_code = intent_escrow::ETimelockNotElapsed)]
fun rotation_rejects_early_execution() {
    let mut w = fixture::new();
    w.rotate_and_wait(rotation_delay() - 1);
    w.execute();
    w.end();
}

#[test, expected_failure(abort_code = intent_escrow::EPendingCommitteeExists)]
fun rotation_rejects_second_proposal() {
    let mut w = fixture::new();
    w.propose(signers(), 3);
    w.propose(signers(), 3);
    w.end();
}

#[test, expected_failure(abort_code = attestation::EInvalidCommittee)]
fun rotation_validates_committee() {
    let mut w = fixture::new();
    w.propose(signers(), 2);
    w.end();
}

#[test, expected_failure(abort_code = intent_escrow::ENoPendingCommittee)]
fun rotation_rejects_execution_after_cancel() {
    let mut w = fixture::new();
    w.rotate_and_wait(rotation_delay());
    w.as_admin!(|cap, escrow| intent_escrow::cancel_committee(cap, escrow));
    w.execute();
    w.end();
}

#[test, expected_failure(abort_code = intent_escrow::ENoPendingCommittee)]
fun rotation_rejects_cancel_without_proposal() {
    let mut w = fixture::new();
    w.as_admin!(|cap, escrow| intent_escrow::cancel_committee(cap, escrow));
    w.end();
}

use fun assert_state as World.assert_state;
use fun open_exclusive as World.open_exclusive;
use fun bad_fill as World.bad_fill;
use fun rotate_and_wait as World.rotate_and_wait;
use fun propose as World.propose;
use fun execute as World.execute;
