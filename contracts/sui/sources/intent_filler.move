/// Destination side of a HyperMesh intent (docs/specs/fills.md).
///
/// `fill` pays the recipient and freezes a `FillRecord` that attesters read at finality. The
/// record states what happened, not whether it satisfies the order: only the origin escrow knows
/// the order.
///
/// The solver is identified by its origin (EVM) address, which must have signed the filling
/// account. Otherwise anyone could record a bad fill in another solver's name and get it slashed.
module hypermesh::intent_filler;

use hypermesh::attestation;
use hypermesh::intent_escrow;
use sui::clock::Clock;
use sui::coin::Coin;
use sui::derived_object;
use sui::event;

// === Errors ===

const EInvalidLength: u64 = 0;
const EZeroAmount: u64 = 1;
/// The signature isn't by the named solver for this filler, intent and sender.
const EWrongSolver: u64 = 2;
/// This solver already filled this intent.
const EAlreadyFilled: u64 = 3;

// === Constants ===

const FILL_AUTH_TAG: vector<u8> = b"HyperMesh:FillAuth:v1";

// === Structs ===

/// Parent of all fill records. Exactly one is created, at publication.
public struct Filler has key { id: UID }

/// Derivation key of a record: one fill per intent and solver.
public struct FillKey has copy, drop, store { intent_id: vector<u8>, solver: vector<u8> }

/// What was delivered. Frozen, so it can never change.
public struct FillRecord has key {
    id: UID,
    intent_id: vector<u8>,
    /// Origin-chain (EVM) address of the solver, 20 bytes.
    solver: vector<u8>,
    output_token: vector<u8>,
    output_amount: u64,
    recipient: address,
    /// Unix seconds.
    fill_timestamp: u64,
}

// === Events ===

public struct FillerCreated has copy, drop { filler: ID }

public struct IntentFilled has copy, drop {
    intent_id: vector<u8>,
    solver: vector<u8>,
    record: ID,
    output_token: vector<u8>,
    output_amount: u64,
    recipient: address,
    fill_timestamp: u64,
}

// === Public functions ===

fun init(ctx: &mut TxContext) {
    let filler = Filler { id: object::new(ctx) };
    event::emit(FillerCreated { filler: object::id(&filler) });
    transfer::share_object(filler);
}

/// Sends the whole `payment` to `recipient` and records the fill.
public fun fill<T>(
    filler: &mut Filler,
    intent_id: vector<u8>,
    recipient: address,
    payment: Coin<T>,
    solver: vector<u8>,
    solver_signature: vector<u8>,
    clock: &Clock,
    ctx: &TxContext,
) {
    assert!(intent_id.length() == 32, EInvalidLength);
    let output_amount = payment.value();
    assert!(output_amount > 0, EZeroAmount);
    let message = filler.auth_message(intent_id, ctx.sender());
    assert!(attestation::recover_signer(&message, &solver_signature) == solver, EWrongSolver);
    let key = FillKey { intent_id, solver };
    assert!(!derived_object::exists(&filler.id, key), EAlreadyFilled);

    let id = derived_object::claim(&mut filler.id, key);
    let output_token = intent_escrow::token_id<T>();
    let fill_timestamp = clock.timestamp_ms() / 1000;
    event::emit(IntentFilled {
        intent_id,
        solver,
        record: id.to_inner(),
        output_token,
        output_amount,
        recipient,
        fill_timestamp,
    });
    transfer::freeze_object(FillRecord {
        id,
        intent_id,
        solver,
        output_token,
        output_amount,
        recipient,
        fill_timestamp,
    });
    transfer::public_transfer(payment, recipient);
}

// === View functions ===

/// The bytes whose keccak256 the solver's origin key signs. Naming the sender makes a published
/// signature useless to anyone else.
public fun auth_message(self: &Filler, intent_id: vector<u8>, sender: address): vector<u8> {
    let mut message = FILL_AUTH_TAG;
    message.append(object::id_address(self).to_bytes());
    message.append(intent_id);
    message.append(sender.to_bytes());
    message
}

/// Address of a solver's record for an intent, whether or not it exists yet.
public fun record_address(self: &Filler, intent_id: vector<u8>, solver: vector<u8>): address {
    derived_object::derive_address(object::id(self), FillKey { intent_id, solver })
}

public fun intent_id(self: &FillRecord): vector<u8> { self.intent_id }

public fun solver(self: &FillRecord): vector<u8> { self.solver }

public fun output_token(self: &FillRecord): vector<u8> { self.output_token }

public fun output_amount(self: &FillRecord): u64 { self.output_amount }

public fun recipient(self: &FillRecord): address { self.recipient }

public fun fill_timestamp(self: &FillRecord): u64 { self.fill_timestamp }

#[test_only]
public fun init_for_testing(ctx: &mut TxContext) { init(ctx) }
