/// Bond conservation (INV-5): a bond only ever moves between free stake, the bond, and a slash.
module hypermesh_specs::registry_specs;

use hypermesh::solver_registry::{Self, Bond, Registry, SolverAccount};
use sui::balance::Balance;

#[mode(spec), ext(spec_only)]
use prover::prover::{asserts, clone, ensures, requires};

#[mode(spec), ext(spec(prove, target = hypermesh::solver_registry::lock_bond))]
fun lock_bond_spec<S>(
    registry: &Registry<S>,
    account: &mut SolverAccount<S>,
    intent_id: vector<u8>,
    ctx: &TxContext,
): Bond<S> {
    let total = account.free_stake().to_int().add(account.locked().to_int());
    // Follows from the coin supply being a u64.
    requires(total.lte(std::u64::max_value!().to_int()));
    asserts(account.solver() == ctx.sender());
    asserts(total.gte(registry.min_stake().to_int()));
    asserts(account.free_stake() >= registry.bond_per_intent());
    let old = clone!(account);
    let bond = solver_registry::lock_bond(registry, account, intent_id, ctx);
    ensures(bond.bond_value() == registry.bond_per_intent());
    ensures(account.free_stake() == old.free_stake() - bond.bond_value());
    ensures(account.locked() == old.locked() + bond.bond_value());
    ensures(account.pending_withdrawal() == old.pending_withdrawal());
    bond
}

#[mode(spec), ext(spec(prove, ignore_abort, target = hypermesh::solver_registry::release))]
fun release_spec<S>(account: &mut SolverAccount<S>, bond: Bond<S>) {
    let amount = bond.bond_value();
    let old = clone!(account);
    solver_registry::release(account, bond);
    ensures(account.free_stake().to_int() == old.free_stake().to_int().add(amount.to_int()));
    ensures(account.locked().to_int() == old.locked().to_int().sub(amount.to_int()));
    ensures(account.pending_withdrawal() == old.pending_withdrawal());
}

/// Slashing returns exactly the bond and never touches free or pending stake.
#[mode(spec), ext(spec(prove, ignore_abort, target = hypermesh::solver_registry::slash))]
fun slash_spec<S>(
    account: &mut SolverAccount<S>,
    bond: Bond<S>,
    recipient: address,
    reason: u8,
): Balance<S> {
    let amount = bond.bond_value();
    let old = clone!(account);
    let funds = solver_registry::slash(account, bond, recipient, reason);
    ensures(funds.value() == amount);
    ensures(account.free_stake() == old.free_stake());
    ensures(account.locked().to_int() == old.locked().to_int().sub(amount.to_int()));
    ensures(account.pending_withdrawal() == old.pending_withdrawal());
    funds
}
