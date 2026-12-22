/// HyperMesh intent escrow (Sui). Same lifecycle as the EVM and Solana escrows
/// (docs/specs/intent-lifecycle.md; Sui specifics in docs/specs/sui-contracts.md).
///
/// `open` (user escrows coins) → `claim` (registered solver locks a bond) → `settle` (M-of-N
/// attestation of a satisfying fill pays the solver and releases the bond). Exits: `cancel`
/// (user, before a claim), `refund` (unclaimed, after the fill deadline), `refund_claimed`
/// (after deadline + grace; slashes the bond to the user) and `report_invalid_fill`.
///
/// Every intent is its own shared object that holds the escrowed coins and the bond. After
/// `open`, transitions only read the `Escrow`, so unrelated intents can execute in parallel.
module hypermesh::intent_escrow;

use hypermesh::attestation::{Self, Committee, Fill};
use hypermesh::solver_registry::{Self, Bond, Registry, SolverAccount};
use std::type_name;
use sui::balance::Balance;
use sui::bcs;
use sui::clock::Clock;
use sui::coin::{Self, Coin};
use sui::derived_object;
use sui::event;
use sui::hash;
use sui::table::{Self, Table};

// === Errors ===

const EInvalidConfig: u64 = 0;
const EPaused: u64 = 1;
const EZeroAmount: u64 = 2;
/// Output token or recipient isn't a non-zero 32-byte value.
const EInvalidDestination: u64 = 3;
const ETokenNotAllowed: u64 = 4;
const EDomainNotSupported: u64 = 5;
const EOpenDeadlinePassed: u64 = 6;
const EInvalidFillDeadline: u64 = 7;
/// The same order (same nonce) was already opened.
const EIntentExists: u64 = 8;
const EInvalidStatus: u64 = 9;
const EFillDeadlinePassed: u64 = 10;
const ENotExclusiveSolver: u64 = 11;
const ENotUser: u64 = 12;
const ERefundNotYetAvailable: u64 = 13;
const EFillMismatch: u64 = 14;
/// The attested fill satisfies the order, so there is nothing to report.
const EFillMatchesOrder: u64 = 15;
/// The attestation is for another intent, escrow or solver.
const EWrongAttestationTarget: u64 = 16;
const EPendingCommitteeExists: u64 = 17;
const ENoPendingCommittee: u64 = 18;
const ETimelockNotElapsed: u64 = 19;

// === Constants ===

const ORDER_TAG: vector<u8> = b"HyperMesh:Order:v1";
const ZERO_BYTES32: vector<u8> = x"0000000000000000000000000000000000000000000000000000000000000000";

// Seconds. Same bounds as the EVM and Solana escrows.
const MAX_FILL_WINDOW: u64 = 7 * 24 * 60 * 60;
const MIN_GRACE: u64 = 10 * 60;
const MAX_GRACE: u64 = 7 * 24 * 60 * 60;
const MIN_ROTATION_DELAY: u64 = 60 * 60;
const MAX_ROTATION_DELAY: u64 = 30 * 24 * 60 * 60;

const STATUS_OPEN: u8 = 0;
const STATUS_CLAIMED: u8 = 1;
const STATUS_SETTLED: u8 = 2;
const STATUS_REFUNDED: u8 = 3;
const STATUS_CANCELLED: u8 = 4;

const SLASH_FAILED_TO_FILL: u8 = 0;
const SLASH_INVALID_FILL: u8 = 1;

// === Structs ===

/// Given to the publisher at publish time and consumed by `setup`, so nobody else can
/// initialize the protocol and it can't be initialized twice.
public struct SetupCap has key, store { id: UID }

public struct AdminCap has key, store { id: UID }

/// Protocol configuration. `S` is the solver stake coin.
public struct Escrow<phantom S> has key {
    id: UID,
    /// HyperMesh domain id of this chain (docs/specs/domains.md).
    origin_domain: u64,
    paused: bool,
    settlement_grace: u64,
    rotation_delay: u64,
    /// Starts at 1 and increments on every committee change.
    epoch: u64,
    committee: Committee,
    pending: Option<PendingCommittee>,
    /// Enabled input tokens, keyed by token id.
    tokens: Table<vector<u8>, bool>,
    domains: Table<u64, bool>,
}

public struct PendingCommittee has copy, drop, store { committee: Committee, eta: u64 }

/// Field-for-field the EVM/Solana `Order`. `input_token` is `token_id<T>()`. Deadlines are
/// Unix seconds.
public struct Order has copy, drop, store {
    user: address,
    input_token: vector<u8>,
    input_amount: u64,
    destination_domain: u64,
    output_token: vector<u8>,
    min_output_amount: u64,
    recipient: vector<u8>,
    /// `@0x0` = any registered solver.
    exclusive_solver: address,
    nonce: u64,
    open_deadline: u64,
    fill_deadline: u64,
}

/// Derivation key of an intent object. Claimed keys are recorded under the `Escrow` forever,
/// which is the replay guard for the intent id and its attestations.
public struct IntentKey(vector<u8>) has copy, drop, store;

public struct Intent<phantom T, phantom S> has key {
    id: UID,
    intent_id: vector<u8>,
    order: Order,
    status: u8,
    /// Claiming solver (`@0x0` until claimed).
    solver: address,
    /// Equals `order.input_amount` while Open or Claimed, zero afterwards.
    funds: Balance<T>,
    /// Present exactly while Claimed.
    bond: Option<Bond<S>>,
}

// === Events ===

public struct SetupCompleted has copy, drop { escrow: ID, registry: ID, origin_domain: u64 }

public struct PausedSet has copy, drop { paused: bool }

public struct InputTokenSet has copy, drop { token: vector<u8>, enabled: bool }

public struct DestinationDomainSet has copy, drop { domain: u64, supported: bool }

public struct CommitteeProposed has copy, drop { committee: Committee, eta: u64 }

public struct CommitteeCancelled has copy, drop {}

public struct CommitteeUpdated has copy, drop { epoch: u64, committee: Committee }

public struct IntentOpened has copy, drop { intent_id: vector<u8>, object: ID, order: Order }

public struct IntentClaimed has copy, drop { intent_id: vector<u8>, solver: address }

public struct IntentSettled has copy, drop {
    intent_id: vector<u8>,
    solver: address,
    destination_tx_ref: vector<u8>,
    output_amount: u64,
    attestation_digest: vector<u8>,
}

public struct InvalidFillReported has copy, drop {
    intent_id: vector<u8>,
    solver: address,
    destination_tx_ref: vector<u8>,
    attestation_digest: vector<u8>,
}

public struct IntentRefunded has copy, drop {
    intent_id: vector<u8>,
    user: address,
    solver_slashed: bool,
}

public struct IntentCancelled has copy, drop { intent_id: vector<u8> }

// === Initialization ===

fun init(ctx: &mut TxContext) {
    transfer::transfer(SetupCap { id: object::new(ctx) }, ctx.sender());
}

/// Creates and shares the escrow and the solver registry. Returns the admin capability.
public fun setup<S>(
    cap: SetupCap,
    origin_domain: u64,
    signers: vector<vector<u8>>,
    threshold: u64,
    rotation_delay: u64,
    settlement_grace: u64,
    min_stake: u64,
    bond_per_intent: u64,
    withdrawal_cooldown: u64,
    ctx: &mut TxContext,
): AdminCap {
    let SetupCap { id } = cap;
    id.delete();
    assert!(
        origin_domain != 0
            && rotation_delay >= MIN_ROTATION_DELAY && rotation_delay <= MAX_ROTATION_DELAY
            && settlement_grace >= MIN_GRACE && settlement_grace <= MAX_GRACE,
        EInvalidConfig,
    );
    let escrow = Escrow<S> {
        id: object::new(ctx),
        origin_domain,
        paused: false,
        settlement_grace,
        rotation_delay,
        epoch: 1,
        committee: attestation::new_committee(signers, threshold),
        pending: option::none(),
        tokens: table::new(ctx),
        domains: table::new(ctx),
    };
    let registry = solver_registry::create<S>(
        min_stake,
        bond_per_intent,
        withdrawal_cooldown,
        ctx,
    );
    event::emit(SetupCompleted { escrow: object::id(&escrow), registry, origin_domain });
    event::emit(CommitteeUpdated { epoch: 1, committee: escrow.committee });
    transfer::share_object(escrow);
    AdminCap { id: object::new(ctx) }
}

// === Admin functions ===

/// Pausing blocks only `open` and `claim`; every exit path keeps working.
public fun set_paused<S>(_: &AdminCap, escrow: &mut Escrow<S>, paused: bool) {
    escrow.paused = paused;
    event::emit(PausedSet { paused });
}

public fun set_input_token<T, S>(_: &AdminCap, escrow: &mut Escrow<S>, enabled: bool) {
    let token = token_id<T>();
    set_flag(&mut escrow.tokens, token, enabled);
    event::emit(InputTokenSet { token, enabled });
}

public fun set_destination_domain<S>(
    _: &AdminCap,
    escrow: &mut Escrow<S>,
    domain: u64,
    supported: bool,
) {
    assert!(domain != 0, EInvalidConfig);
    set_flag(&mut escrow.domains, domain, supported);
    event::emit(DestinationDomainSet { domain, supported });
}

/// Starts a timelocked committee rotation.
public fun propose_committee<S>(
    _: &AdminCap,
    escrow: &mut Escrow<S>,
    signers: vector<vector<u8>>,
    threshold: u64,
    clock: &Clock,
) {
    assert!(escrow.pending.is_none(), EPendingCommitteeExists);
    let committee = attestation::new_committee(signers, threshold);
    let eta = now(clock) + escrow.rotation_delay;
    escrow.pending = option::some(PendingCommittee { committee, eta });
    event::emit(CommitteeProposed { committee, eta });
}

public fun cancel_committee<S>(_: &AdminCap, escrow: &mut Escrow<S>) {
    assert!(escrow.pending.is_some(), ENoPendingCommittee);
    escrow.pending = option::none();
    event::emit(CommitteeCancelled {});
}

/// Applies the pending committee once its timelock has elapsed. Permissionless.
public fun execute_committee<S>(escrow: &mut Escrow<S>, clock: &Clock) {
    assert!(escrow.pending.is_some(), ENoPendingCommittee);
    let PendingCommittee { committee, eta } = escrow.pending.extract();
    assert!(now(clock) >= eta, ETimelockNotElapsed);
    escrow.committee = committee;
    escrow.epoch = escrow.epoch + 1;
    event::emit(CommitteeUpdated { epoch: escrow.epoch, committee });
}

// === Lifecycle ===

/// Escrows the whole `input` coin for an order by the sender. Returns the intent id; the
/// intent object lives at `intent_address(escrow, intent_id)`.
public fun open<T, S>(
    escrow: &mut Escrow<S>,
    input: Coin<T>,
    destination_domain: u64,
    output_token: vector<u8>,
    min_output_amount: u64,
    recipient: vector<u8>,
    exclusive_solver: address,
    nonce: u64,
    open_deadline: u64,
    fill_deadline: u64,
    clock: &Clock,
    ctx: &TxContext,
): vector<u8> {
    assert!(!escrow.paused, EPaused);
    let order = Order {
        user: ctx.sender(),
        input_token: token_id<T>(),
        input_amount: input.value(),
        destination_domain,
        output_token,
        min_output_amount,
        recipient,
        exclusive_solver,
        nonce,
        open_deadline,
        fill_deadline,
    };
    assert!(is_enabled(&escrow.tokens, order.input_token), ETokenNotAllowed);
    assert!(is_enabled(&escrow.domains, destination_domain), EDomainNotSupported);
    assert!(order.input_amount > 0 && min_output_amount > 0, EZeroAmount);
    assert!(is_nonzero_bytes32(&output_token), EInvalidDestination);
    assert!(is_nonzero_bytes32(&recipient), EInvalidDestination);
    let now = now(clock);
    assert!(now <= open_deadline, EOpenDeadlinePassed);
    assert!(valid_fill_deadline(now, open_deadline, fill_deadline), EInvalidFillDeadline);

    let intent_id = compute_intent_id(escrow.origin_domain, object::id_address(escrow), &order);
    assert!(!derived_object::exists(&escrow.id, IntentKey(intent_id)), EIntentExists);
    let id = derived_object::claim(&mut escrow.id, IntentKey(intent_id));
    event::emit(IntentOpened { intent_id, object: id.to_inner(), order });
    transfer::share_object(Intent<T, S> {
        id,
        intent_id,
        order,
        status: STATUS_OPEN,
        solver: @0x0,
        funds: input.into_balance(),
        bond: option::none(),
    });
    intent_id
}

/// A registered solver commits to fill the intent and locks one bond.
public fun claim<T, S>(
    escrow: &Escrow<S>,
    registry: &Registry<S>,
    account: &mut SolverAccount<S>,
    intent: &mut Intent<T, S>,
    clock: &Clock,
    ctx: &TxContext,
) {
    assert!(!escrow.paused, EPaused);
    assert!(intent.status == STATUS_OPEN, EInvalidStatus);
    assert!(now(clock) <= intent.order.fill_deadline, EFillDeadlinePassed);
    let solver = ctx.sender();
    let exclusive = intent.order.exclusive_solver;
    assert!(exclusive == @0x0 || exclusive == solver, ENotExclusiveSolver);
    intent.status = STATUS_CLAIMED;
    intent.solver = solver;
    intent.bond.fill(solver_registry::lock_bond(registry, account, intent.intent_id, ctx));
    event::emit(IntentClaimed { intent_id: intent.intent_id, solver });
}

/// Pays the claiming solver once the committee attests a fill that satisfies the order.
/// Permissionless.
public fun settle<T, S>(
    escrow: &Escrow<S>,
    account: &mut SolverAccount<S>,
    intent: &mut Intent<T, S>,
    fill: Fill,
    signatures: vector<vector<u8>>,
    ctx: &mut TxContext,
) {
    let digest = check_attestation(escrow, intent, &fill, &signatures);
    assert!(terms_satisfied(&intent.order, &fill), EFillMismatch);
    intent.status = STATUS_SETTLED;
    solver_registry::release(account, intent.bond.extract());
    event::emit(IntentSettled {
        intent_id: intent.intent_id,
        solver: intent.solver,
        destination_tx_ref: fill.destination_tx_ref(),
        output_amount: fill.output_amount(),
        attestation_digest: digest,
    });
    let solver = intent.solver;
    intent.pay_out(solver, ctx);
}

/// Refunds the user and slashes the solver when the committee attests a fill by the claiming
/// solver that violates the order. Permissionless.
public fun report_invalid_fill<T, S>(
    escrow: &Escrow<S>,
    account: &mut SolverAccount<S>,
    intent: &mut Intent<T, S>,
    fill: Fill,
    signatures: vector<vector<u8>>,
    ctx: &mut TxContext,
) {
    let digest = check_attestation(escrow, intent, &fill, &signatures);
    assert!(!terms_satisfied(&intent.order, &fill), EFillMatchesOrder);
    event::emit(InvalidFillReported {
        intent_id: intent.intent_id,
        solver: intent.solver,
        destination_tx_ref: fill.destination_tx_ref(),
        attestation_digest: digest,
    });
    intent.refund_and_slash(account, SLASH_INVALID_FILL, ctx);
}

/// Refunds an unclaimed intent after its fill deadline. Permissionless.
public fun refund<T, S>(intent: &mut Intent<T, S>, clock: &Clock, ctx: &mut TxContext) {
    assert!(intent.status == STATUS_OPEN, EInvalidStatus);
    assert!(now(clock) > intent.order.fill_deadline, ERefundNotYetAvailable);
    intent.status = STATUS_REFUNDED;
    let user = intent.order.user;
    event::emit(IntentRefunded { intent_id: intent.intent_id, user, solver_slashed: false });
    intent.pay_out(user, ctx);
}

/// Refunds a claimed intent that wasn't settled by `fill_deadline + settlement_grace` and
/// slashes the solver's bond to the user. Permissionless.
public fun refund_claimed<T, S>(
    escrow: &Escrow<S>,
    account: &mut SolverAccount<S>,
    intent: &mut Intent<T, S>,
    clock: &Clock,
    ctx: &mut TxContext,
) {
    assert!(intent.status == STATUS_CLAIMED, EInvalidStatus);
    assert!(
        now(clock) > intent.order.fill_deadline + escrow.settlement_grace,
        ERefundNotYetAvailable,
    );
    intent.refund_and_slash(account, SLASH_FAILED_TO_FILL, ctx);
}

/// The user withdraws an intent nobody has claimed yet.
public fun cancel<T, S>(intent: &mut Intent<T, S>, ctx: &mut TxContext) {
    assert!(ctx.sender() == intent.order.user, ENotUser);
    assert!(intent.status == STATUS_OPEN, EInvalidStatus);
    intent.status = STATUS_CANCELLED;
    event::emit(IntentCancelled { intent_id: intent.intent_id });
    let user = intent.order.user;
    intent.pay_out(user, ctx);
}

// === View functions ===

/// 32-byte id of a Sui coin type, used wherever a HyperMesh order names a Sui token:
/// keccak256 of the canonical type string (`<64 hex digits>::module::Name`, original package id).
public fun token_id<T>(): vector<u8> {
    hash::keccak256(type_name::with_original_ids<T>().as_string().as_bytes())
}

/// `keccak256(ORDER_TAG || origin_domain || escrow || order)`, integers little-endian.
public fun compute_intent_id(origin_domain: u64, escrow: address, order: &Order): vector<u8> {
    let mut message = ORDER_TAG;
    message.append(bcs::to_bytes(&origin_domain));
    message.append(escrow.to_bytes());
    message.append(order.user.to_bytes());
    message.append(order.input_token);
    message.append(bcs::to_bytes(&order.input_amount));
    message.append(bcs::to_bytes(&order.destination_domain));
    message.append(order.output_token);
    message.append(bcs::to_bytes(&order.min_output_amount));
    message.append(order.recipient);
    message.append(order.exclusive_solver.to_bytes());
    message.append(bcs::to_bytes(&order.nonce));
    message.append(bcs::to_bytes(&order.open_deadline));
    message.append(bcs::to_bytes(&order.fill_deadline));
    hash::keccak256(&message)
}

public fun intent_address<S>(escrow: &Escrow<S>, intent_id: vector<u8>): address {
    derived_object::derive_address(object::id(escrow), IntentKey(intent_id))
}

/// Whether an attested fill satisfies the order's terms.
public fun terms_satisfied(order: &Order, fill: &Fill): bool {
    fill.destination_domain() == order.destination_domain
        && fill.output_token() == order.output_token
        && fill.recipient() == order.recipient
        && fill.output_amount() >= order.min_output_amount
        && fill.fill_timestamp() <= order.fill_deadline
}

public fun valid_fill_deadline(now: u64, open_deadline: u64, fill_deadline: u64): bool {
    fill_deadline > now && fill_deadline - now <= MAX_FILL_WINDOW && open_deadline <= fill_deadline
}

public fun is_token_enabled<T, S>(self: &Escrow<S>): bool {
    is_enabled(&self.tokens, token_id<T>())
}

public fun is_domain_supported<S>(self: &Escrow<S>, domain: u64): bool {
    is_enabled(&self.domains, domain)
}

public fun is_paused<S>(self: &Escrow<S>): bool { self.paused }

public fun origin_domain<S>(self: &Escrow<S>): u64 { self.origin_domain }

public fun epoch<S>(self: &Escrow<S>): u64 { self.epoch }

public fun committee<S>(self: &Escrow<S>): Committee { self.committee }

public fun has_pending_committee<S>(self: &Escrow<S>): bool { self.pending.is_some() }

public fun intent_id<T, S>(self: &Intent<T, S>): vector<u8> { self.intent_id }

public fun order<T, S>(self: &Intent<T, S>): Order { self.order }

public fun user<T, S>(self: &Intent<T, S>): address { self.order.user }

public fun fill_deadline<T, S>(self: &Intent<T, S>): u64 { self.order.fill_deadline }

public fun status<T, S>(self: &Intent<T, S>): u8 { self.status }

public fun intent_solver<T, S>(self: &Intent<T, S>): address { self.solver }

public fun escrowed<T, S>(self: &Intent<T, S>): u64 { self.funds.value() }

public fun bonded<T, S>(self: &Intent<T, S>): u64 {
    if (self.bond.is_some()) self.bond.borrow().bond_value() else 0
}

// === Private functions ===

fun now(clock: &Clock): u64 { clock.timestamp_ms() / 1000 }

fun set_flag<K: copy + drop + store>(flags: &mut Table<K, bool>, key: K, value: bool) {
    if (flags.contains(key)) *flags.borrow_mut(key) = value else flags.add(key, value);
}

fun is_enabled<K: copy + drop + store>(flags: &Table<K, bool>, key: K): bool {
    flags.contains(key) && *flags.borrow(key)
}

fun is_nonzero_bytes32(value: &vector<u8>): bool {
    value.length() == 32 && *value != ZERO_BYTES32
}

/// Checks status, target and quorum. Returns the attested digest.
fun check_attestation<T, S>(
    escrow: &Escrow<S>,
    intent: &Intent<T, S>,
    fill: &Fill,
    signatures: &vector<vector<u8>>,
): vector<u8> {
    assert!(intent.status == STATUS_CLAIMED, EInvalidStatus);
    assert!(
        fill.intent_id() == intent.intent_id
            && fill.escrow() == object::id_address(escrow)
            && fill.solver() == intent.solver,
        EWrongAttestationTarget,
    );
    let message = attestation::fill_message(escrow.origin_domain, fill);
    escrow.committee.verify(&message, signatures);
    hash::keccak256(&message)
}

fun refund_and_slash<T, S>(
    intent: &mut Intent<T, S>,
    account: &mut SolverAccount<S>,
    reason: u8,
    ctx: &mut TxContext,
) {
    intent.status = STATUS_REFUNDED;
    let user = intent.order.user;
    let bond = solver_registry::slash(account, intent.bond.extract(), user, reason);
    transfer::public_transfer(coin::from_balance(bond, ctx), user);
    event::emit(IntentRefunded { intent_id: intent.intent_id, user, solver_slashed: true });
    intent.pay_out(user, ctx);
}

fun pay_out<T, S>(intent: &mut Intent<T, S>, to: address, ctx: &mut TxContext) {
    transfer::public_transfer(coin::from_balance(intent.funds.withdraw_all(), ctx), to);
}

// === Test-only functions ===

#[test_only]
public fun init_for_testing(ctx: &mut TxContext) { init(ctx) }

#[test_only]
public fun new_order_for_testing(
    user: address,
    input_token: vector<u8>,
    input_amount: u64,
    destination_domain: u64,
    output_token: vector<u8>,
    min_output_amount: u64,
    recipient: vector<u8>,
    exclusive_solver: address,
    nonce: u64,
    open_deadline: u64,
    fill_deadline: u64,
): Order {
    Order {
        user, input_token, input_amount, destination_domain, output_token, min_output_amount,
        recipient, exclusive_solver, nonce, open_deadline, fill_deadline,
    }
}
