#[test_only, allow(deprecated_usage)]
module hypermesh::intent_filler_tests;

use hypermesh::fixture::{Self, USDC, filled, signers, solver, stranger};
use hypermesh::intent_escrow;
use hypermesh::intent_filler::{Self, Filler, FillRecord};
use sui::clock;
use sui::coin::{Self, Coin};
use sui::test_scenario::{Self as ts, Scenario};

const RECIPIENT: address = @0xCAFE;
const NOW: u64 = 1_750_000_000;

fun start(): Scenario {
    let mut s = ts::begin(solver());
    intent_filler::init_for_testing(s.ctx());
    let mut clock = clock::create_for_testing(s.ctx());
    clock.set_for_testing(NOW * 1000);
    clock.destroy_for_testing();
    s
}

/// `sender` fills intent `id` as committee key `named`, with a signature by key `signer` that
/// authorizes `authorized`.
fun fill_as(
    s: &mut Scenario,
    id: vector<u8>,
    sender: address,
    authorized: address,
    named: u64,
    signer: u64,
    amount: u64,
) {
    s.next_tx(sender);
    let mut filler = s.take_shared<Filler>();
    let message = filler.auth_message(id, authorized);
    let signature = fixture::sign_message(&message, vector[signer])[0];
    let clock = clock::create_for_testing(s.ctx()); // starts at the current test time
    let payment = coin::mint_for_testing<USDC>(amount, s.ctx());
    filler.fill(id, RECIPIENT, payment, signers()[named], signature, &clock, s.ctx());
    clock.destroy_for_testing();
    ts::return_shared(filler);
}

#[test]
fun fill_pays_recipient_and_freezes_the_record() {
    let mut s = start();
    let id = filled(7);
    fill_as(&mut s, id, solver(), solver(), 0, 0, 500);
    s.next_tx(RECIPIENT);
    let coin = s.take_from_sender<Coin<USDC>>();
    assert!(coin.burn_for_testing() == 500);
    let filler = s.take_shared<Filler>();
    let record = s.take_immutable<FillRecord>();
    assert!(object::id_address(&record) == filler.record_address(id, signers()[0]));
    assert!(record.intent_id() == id && record.solver() == signers()[0]);
    assert!(record.output_token() == intent_escrow::token_id<USDC>());
    assert!(record.output_amount() == 500 && record.recipient() == RECIPIENT);
    assert!(record.fill_timestamp() == NOW);
    ts::return_immutable(record);
    ts::return_shared(filler);
    s.end();
}

#[test]
fun another_solver_cannot_block_the_claiming_solver() {
    let mut s = start();
    fill_as(&mut s, filled(7), stranger(), stranger(), 1, 1, 1);
    fill_as(&mut s, filled(7), solver(), solver(), 0, 0, 500);
    fill_as(&mut s, filled(8), solver(), solver(), 0, 0, 500);
    s.end();
}

#[test, expected_failure(abort_code = intent_filler::EAlreadyFilled)]
fun rejects_second_fill_by_the_same_solver() {
    let mut s = start();
    fill_as(&mut s, filled(7), solver(), solver(), 0, 0, 500);
    fill_as(&mut s, filled(7), solver(), solver(), 0, 0, 500);
    abort 99
}

#[test, expected_failure(abort_code = intent_filler::EWrongSolver)]
fun rejects_a_signature_by_another_key() {
    let mut s = start();
    fill_as(&mut s, filled(7), solver(), solver(), 0, 1, 500);
    abort 99
}

#[test, expected_failure(abort_code = intent_filler::EWrongSolver)]
fun rejects_a_stolen_signature() {
    let mut s = start();
    // The real solver authorized `solver()`; a stranger submits that signature.
    fill_as(&mut s, filled(7), stranger(), solver(), 0, 0, 1);
    abort 99
}

#[test, expected_failure(abort_code = intent_filler::EZeroAmount)]
fun rejects_zero_amount() {
    let mut s = start();
    fill_as(&mut s, filled(7), solver(), solver(), 0, 0, 0);
    abort 99
}

#[test, expected_failure(abort_code = intent_filler::EInvalidLength)]
fun rejects_short_intent_id() {
    let mut s = start();
    fill_as(&mut s, b"short", solver(), solver(), 0, 0, 1);
    abort 99
}
