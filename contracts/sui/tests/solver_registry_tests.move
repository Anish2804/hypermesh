#[test_only]
module hypermesh::solver_registry_tests;

use hypermesh::fixture::{Self, STAKE, solver, solver2, stranger, min_stake, bond, cooldown, t0};
use hypermesh::solver_registry;
use sui::test_scenario as ts;

#[test]
fun stake_withdraw_lifecycle() {
    let mut w = fixture::new();
    w.add_stake(solver(), solver(), 500);
    w.request_withdrawal(solver(), solver(), 300);
    let (free, locked, pending) = w.stake_state(solver());
    assert!(free == min_stake() + 200 && locked == 0 && pending == 300);
    // A second request adds up and restarts the cooldown.
    w.set_time(t0() + 100);
    w.request_withdrawal(solver(), solver(), 50);
    w.set_time(t0() + 100 + cooldown());
    assert!(w.withdraw(solver(), solver()) == 350);
    let (free, _, pending) = w.stake_state(solver());
    assert!(free == min_stake() + 150 && pending == 0);
    w.end();
}

#[test]
fun views() {
    let mut w = fixture::new();
    w.request_withdrawal(solver(), solver(), 1);
    w.scenario().next_tx(solver());
    let registry = w.take_registry();
    assert!(registry.min_stake() == min_stake() && registry.bond_per_intent() == bond());
    assert!(registry.withdrawal_cooldown() == cooldown());
    let account = w.take_account_with(&registry, solver());
    assert!(account.solver() == solver() && account.stake() == min_stake() - 1);
    assert!(account.withdrawable_at() == t0() + cooldown());
    assert!(account.successful_fills() == 0 && account.slashes() == 0);
    ts::return_shared(account);
    ts::return_shared(registry);
    w.end();
}

#[test, expected_failure(abort_code = solver_registry::EStakeBelowMinimum)]
fun register_rejects_small_stake() {
    let mut w = fixture::new();
    w.register(solver2(), min_stake() - 1);
    w.end();
}

#[test, expected_failure(abort_code = solver_registry::EAlreadyRegistered)]
fun register_rejects_second_account() {
    let mut w = fixture::new();
    w.register(solver(), min_stake());
    w.end();
}

#[test, expected_failure(abort_code = solver_registry::ENotSolver)]
fun add_stake_rejects_stranger() {
    let mut w = fixture::new();
    w.add_stake(stranger(), solver(), 1);
    w.end();
}

#[test, expected_failure(abort_code = solver_registry::EZeroAmount)]
fun add_stake_rejects_zero() {
    let mut w = fixture::new();
    w.add_stake(solver(), solver(), 0);
    w.end();
}

#[test, expected_failure(abort_code = solver_registry::ENotSolver)]
fun request_withdrawal_rejects_stranger() {
    let mut w = fixture::new();
    w.request_withdrawal(stranger(), solver(), 1);
    w.end();
}

#[test, expected_failure(abort_code = solver_registry::EZeroAmount)]
fun request_withdrawal_rejects_zero() {
    let mut w = fixture::new();
    w.request_withdrawal(solver(), solver(), 0);
    w.end();
}

/// INV-5: bonded stake can't be withdrawn.
#[test, expected_failure(abort_code = solver_registry::EInsufficientFreeStake)]
fun request_withdrawal_rejects_locked_stake() {
    let mut w = fixture::new();
    let id = w.open(1);
    w.claim(solver(), id);
    w.request_withdrawal(solver(), solver(), min_stake() - bond() + 1);
    w.end();
}

#[test, expected_failure(abort_code = solver_registry::ENotSolver)]
fun withdraw_rejects_stranger() {
    let mut w = fixture::new();
    w.request_withdrawal(solver(), solver(), 1);
    w.set_time(t0() + cooldown());
    w.withdraw(stranger(), solver());
    w.end();
}

#[test, expected_failure(abort_code = solver_registry::ENothingToWithdraw)]
fun withdraw_rejects_nothing_pending() {
    let mut w = fixture::new();
    w.withdraw(solver(), solver());
    w.end();
}

#[test, expected_failure(abort_code = solver_registry::EWithdrawalNotReady)]
fun withdraw_rejects_before_cooldown() {
    let mut w = fixture::new();
    w.request_withdrawal(solver(), solver(), 1);
    w.set_time(t0() + cooldown() - 1);
    w.withdraw(solver(), solver());
    w.end();
}

fun lock_and(slash: bool) {
    let mut w = fixture::new();
    w.register(solver2(), min_stake());
    w.scenario().next_tx(solver());
    let registry = w.take_registry();
    let mut account = w.take_account_with(&registry, solver());
    let mut other = w.take_account_with(&registry, solver2());
    let bond = registry.lock_bond(&mut account, fixture::filled(1), w.scenario().ctx());
    if (slash) fixture::discard(other.slash<STAKE>(bond, @0x1, 0)) else other.release(bond);
    ts::return_shared(registry);
    ts::return_shared(account);
    ts::return_shared(other);
    w.end();
}

#[test, expected_failure(abort_code = solver_registry::EWrongAccount)]
fun release_rejects_another_account() { lock_and(false) }

#[test, expected_failure(abort_code = solver_registry::EWrongAccount)]
fun slash_rejects_another_account() { lock_and(true) }

fun setup(min_stake: u64, bond: u64, cooldown: u64) {
    let mut w = fixture::published();
    w.setup_with(2001, 3600, 600, min_stake, bond, cooldown);
    w.end();
}

#[test]
fun config_bounds_accepted() { setup(1, 1, 30 * 24 * 3600) }

#[test, expected_failure(abort_code = solver_registry::EInvalidConfig)]
fun config_rejects_zero_bond() { setup(1, 0, 0) }

#[test, expected_failure(abort_code = solver_registry::EInvalidConfig)]
fun config_rejects_min_stake_below_bond() { setup(1, 2, 0) }

#[test, expected_failure(abort_code = solver_registry::EInvalidConfig)]
fun config_rejects_long_cooldown() { setup(1, 1, 30 * 24 * 3600 + 1) }
