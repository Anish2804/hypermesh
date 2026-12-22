/// Solver stakes and per-intent bonds (docs/specs/slashing.md).
///
/// Each solver has its own shared `SolverAccount`, so intents of different solvers never contend.
/// Locking a bond moves real coins out of the account into a linear `Bond`, which has no `drop`:
/// it can only end in `release` or `slash`. Both are `public(package)`, so only the escrow
/// module can call them. That replaces the bound escrow authority of the EVM and Solana versions.
module hypermesh::solver_registry;

use sui::balance::{Self, Balance};
use sui::clock::Clock;
use sui::coin::{Self, Coin};
use sui::derived_object;
use sui::event;

// === Errors ===

const EInvalidConfig: u64 = 0;
const EAlreadyRegistered: u64 = 1;
const EStakeBelowMinimum: u64 = 2;
const EZeroAmount: u64 = 3;
const ENotSolver: u64 = 4;
const EInsufficientFreeStake: u64 = 5;
const ENothingToWithdraw: u64 = 6;
const EWithdrawalNotReady: u64 = 7;
/// The bond was locked from another solver's account.
const EWrongAccount: u64 = 8;

// === Constants ===

const MAX_COOLDOWN: u64 = 30 * 24 * 60 * 60;

// === Structs ===

/// Registry parameters. Exactly one exists: it's created by the escrow's one-time setup.
public struct Registry<phantom S> has key {
    id: UID,
    min_stake: u64,
    bond_per_intent: u64,
    /// Seconds.
    withdrawal_cooldown: u64,
}

/// Derivation key of a solver's account: one account per address.
public struct SolverKey(address) has copy, drop, store;

public struct SolverAccount<phantom S> has key {
    id: UID,
    solver: address,
    /// Stake that isn't bonded.
    free: Balance<S>,
    /// Sum of this solver's outstanding bonds; the coins are inside the `Bond`s.
    locked: u64,
    pending: Balance<S>,
    /// Unix seconds.
    withdrawable_at: u64,
    successful_fills: u64,
    slashes: u64,
}

/// Coins locked for one claimed intent.
public struct Bond<phantom S> has store {
    account: ID,
    intent_id: vector<u8>,
    funds: Balance<S>,
}

// === Events ===

public struct SolverRegistered has copy, drop { solver: address, account: ID, stake: u64 }

public struct StakeAdded has copy, drop { solver: address, amount: u64, stake: u64 }

public struct WithdrawalRequested has copy, drop {
    solver: address,
    amount: u64,
    withdrawable_at: u64,
}

public struct Withdrawn has copy, drop { solver: address, amount: u64 }

public struct BondLocked has copy, drop { solver: address, intent_id: vector<u8>, amount: u64 }

public struct BondReleased has copy, drop { solver: address, intent_id: vector<u8>, amount: u64 }

public struct Slashed has copy, drop {
    solver: address,
    intent_id: vector<u8>,
    amount: u64,
    recipient: address,
    reason: u8,
}

// === Public functions ===

/// Registers the sender with an initial stake of at least `min_stake`.
public fun register<S>(registry: &mut Registry<S>, stake: Coin<S>, ctx: &TxContext) {
    let solver = ctx.sender();
    let amount = stake.value();
    assert!(amount >= registry.min_stake, EStakeBelowMinimum);
    assert!(!derived_object::exists(&registry.id, SolverKey(solver)), EAlreadyRegistered);
    let id = derived_object::claim(&mut registry.id, SolverKey(solver));
    event::emit(SolverRegistered { solver, account: id.to_inner(), stake: amount });
    transfer::share_object(SolverAccount<S> {
        id,
        solver,
        free: stake.into_balance(),
        locked: 0,
        pending: balance::zero(),
        withdrawable_at: 0,
        successful_fills: 0,
        slashes: 0,
    });
}

public fun add_stake<S>(account: &mut SolverAccount<S>, stake: Coin<S>, ctx: &TxContext) {
    account.assert_solver(ctx);
    let amount = stake.value();
    assert!(amount > 0, EZeroAmount);
    account.free.join(stake.into_balance());
    event::emit(StakeAdded { solver: account.solver, amount, stake: account.stake() });
}

/// Moves free stake into the pending withdrawal and restarts the cooldown.
public fun request_withdrawal<S>(
    registry: &Registry<S>,
    account: &mut SolverAccount<S>,
    amount: u64,
    clock: &Clock,
    ctx: &TxContext,
) {
    account.assert_solver(ctx);
    assert!(amount > 0, EZeroAmount);
    assert!(amount <= account.free.value(), EInsufficientFreeStake);
    account.pending.join(account.free.split(amount));
    account.withdrawable_at = clock.timestamp_ms() / 1000 + registry.withdrawal_cooldown;
    event::emit(WithdrawalRequested {
        solver: account.solver,
        amount,
        withdrawable_at: account.withdrawable_at,
    });
}

/// Takes the whole pending amount once the cooldown has elapsed.
public fun withdraw<S>(
    account: &mut SolverAccount<S>,
    clock: &Clock,
    ctx: &mut TxContext,
): Coin<S> {
    account.assert_solver(ctx);
    let amount = account.pending.value();
    assert!(amount > 0, ENothingToWithdraw);
    assert!(clock.timestamp_ms() / 1000 >= account.withdrawable_at, EWithdrawalNotReady);
    event::emit(Withdrawn { solver: account.solver, amount });
    coin::from_balance(account.pending.withdraw_all(), ctx)
}

// === Package functions (escrow only) ===

public(package) fun create<S>(
    min_stake: u64,
    bond_per_intent: u64,
    withdrawal_cooldown: u64,
    ctx: &mut TxContext,
): ID {
    assert!(
        bond_per_intent > 0
            && min_stake >= bond_per_intent
            && withdrawal_cooldown <= MAX_COOLDOWN,
        EInvalidConfig,
    );
    let registry = Registry<S> {
        id: object::new(ctx),
        min_stake,
        bond_per_intent,
        withdrawal_cooldown,
    };
    let id = object::id(&registry);
    transfer::share_object(registry);
    id
}

/// Locks one bond for `intent_id`. The sender must own the account.
public(package) fun lock_bond<S>(
    registry: &Registry<S>,
    account: &mut SolverAccount<S>,
    intent_id: vector<u8>,
    ctx: &TxContext,
): Bond<S> {
    account.assert_solver(ctx);
    assert!(account.stake() >= registry.min_stake, EStakeBelowMinimum);
    let amount = registry.bond_per_intent;
    assert!(account.free.value() >= amount, EInsufficientFreeStake);
    account.locked = account.locked + amount;
    event::emit(BondLocked { solver: account.solver, intent_id, amount });
    Bond { account: object::id(account), intent_id, funds: account.free.split(amount) }
}

/// Returns the bond to the solver's free stake after a valid settlement.
public(package) fun release<S>(account: &mut SolverAccount<S>, bond: Bond<S>) {
    let Bond { account: account_id, intent_id, funds } = bond;
    assert!(account_id == object::id(account), EWrongAccount);
    let amount = funds.value();
    account.locked = account.locked - amount;
    account.free.join(funds);
    account.successful_fills = account.successful_fills + 1;
    event::emit(BondReleased { solver: account.solver, intent_id, amount });
}

/// Takes the bond from the solver for `recipient`. The caller must deliver the returned coins.
public(package) fun slash<S>(
    account: &mut SolverAccount<S>,
    bond: Bond<S>,
    recipient: address,
    reason: u8,
): Balance<S> {
    let Bond { account: account_id, intent_id, funds } = bond;
    assert!(account_id == object::id(account), EWrongAccount);
    let amount = funds.value();
    account.locked = account.locked - amount;
    account.slashes = account.slashes + 1;
    event::emit(Slashed { solver: account.solver, intent_id, amount, recipient, reason });
    funds
}

// === View functions ===

public fun min_stake<S>(self: &Registry<S>): u64 { self.min_stake }

public fun bond_per_intent<S>(self: &Registry<S>): u64 { self.bond_per_intent }

public fun withdrawal_cooldown<S>(self: &Registry<S>): u64 { self.withdrawal_cooldown }

/// Address of `solver`'s account object, whether or not it is registered yet.
public fun account_address<S>(self: &Registry<S>, solver: address): address {
    derived_object::derive_address(object::id(self), SolverKey(solver))
}

public fun solver<S>(self: &SolverAccount<S>): address { self.solver }

/// Total stake: free plus bonded, without pending withdrawals.
public fun stake<S>(self: &SolverAccount<S>): u64 { self.free.value() + self.locked }

public fun free_stake<S>(self: &SolverAccount<S>): u64 { self.free.value() }

public fun locked<S>(self: &SolverAccount<S>): u64 { self.locked }

public fun pending_withdrawal<S>(self: &SolverAccount<S>): u64 { self.pending.value() }

public fun withdrawable_at<S>(self: &SolverAccount<S>): u64 { self.withdrawable_at }

public fun successful_fills<S>(self: &SolverAccount<S>): u64 { self.successful_fills }

public fun slashes<S>(self: &SolverAccount<S>): u64 { self.slashes }

public fun bond_value<S>(self: &Bond<S>): u64 { self.funds.value() }

// === Private functions ===

fun assert_solver<S>(self: &SolverAccount<S>, ctx: &TxContext) {
    assert!(self.solver == ctx.sender(), ENotSolver);
}
