// Shared world for the escrow and registry suites. Constants mirror the EVM `BaseTest` and the
// Solana harness: 3-of-5 secp256k1 committee, one registered solver, one funded user.
// The replacement for the deprecated test clock can only move time forward between transactions.
#[test_only, allow(deprecated_usage)]
module hypermesh::fixture;

use hypermesh::attestation::{Self, Fill};
use hypermesh::intent_escrow::{Self, AdminCap, Escrow, Intent, SetupCap};
use hypermesh::solver_registry::{Registry, SolverAccount};
use std::unit_test::destroy;
use sui::clock::{Self, Clock};
use sui::coin::{Self, Coin};
use sui::ecdsa_k1;
use sui::test_scenario::{Self as ts, Scenario};

/// Input token and stake token.
public struct USDC has drop {}
public struct STAKE has drop {}
/// Never allow-listed.
public struct OTHER has drop {}

const ADMIN: address = @0xAD;
const USER: address = @0xB0B;
const SOLVER: address = @0x501;
const SOLVER2: address = @0x502;
const STRANGER: address = @0xBAD;

const ORIGIN: u64 = 2001;
const DESTINATION: u64 = 1001;
const T0: u64 = 1_750_000_000;
const AMOUNT: u64 = 1_000_000_000;
const MIN_OUT: u64 = 990_000_000;
const MIN_STAKE: u64 = 1_000_000_000;
const BOND: u64 = 100_000_000;
const COOLDOWN: u64 = 3 * 24 * 3600;
const ROTATION_DELAY: u64 = 2 * 24 * 3600;
const GRACE: u64 = 3600;

/// Public Anvil dev keys, ordered by address. Worthless by design.
const KEYS: vector<vector<u8>> = vector[
    x"47e179ec197488593b187f80a00eb0da91f1b9d0b13f8733639f19c30a34926a",
    x"5de4111afa1a4b94908f83103eb1f1706367c2e68ca870fc3fb9a804cdab365a",
    x"59c6995e998f97a5a0044966f0945389dc9e86dae88c7a8412f4603b6b78690d",
    x"7c852118294e51e653712a81e05800f419141751be58f605c371e15141b007a6",
    x"ac0974bec39a17e36ba4a6b4d238ff944bacb478cbed5efcae784d7bf4f2ff80",
];
const SIGNERS: vector<vector<u8>> = vector[
    x"15d34aaf54267db7d7c367839aaf71a00a2c6a65",
    x"3c44cdddb6a900fa2b585dd299e03d12fa4293bc",
    x"70997970c51812dc3a010c7d01b50e0d17dc79c8",
    x"90f79bf6eb2c4f870365e785982e1f101e93b906",
    x"f39fd6e51aad88f6f4ce6ab8827279cfffb92266",
];

public struct World { scenario: Scenario, clock: Clock }

public fun admin(): address { ADMIN }
public fun user(): address { USER }
public fun solver(): address { SOLVER }
public fun solver2(): address { SOLVER2 }
public fun stranger(): address { STRANGER }
public fun destination(): u64 { DESTINATION }
public fun t0(): u64 { T0 }
public fun amount(): u64 { AMOUNT }
public fun min_out(): u64 { MIN_OUT }
public fun min_stake(): u64 { MIN_STAKE }
public fun bond(): u64 { BOND }
public fun cooldown(): u64 { COOLDOWN }
public fun rotation_delay(): u64 { ROTATION_DELAY }
public fun grace(): u64 { GRACE }
public fun signers(): vector<vector<u8>> { SIGNERS }
public fun output_token(): vector<u8> { filled(0xC3) }
public fun recipient(): vector<u8> { filled(0xD4) }

public fun filled(byte: u8): vector<u8> { vector::tabulate!(32, |_| byte) }

/// Published but not set up.
public fun published(): World {
    let mut scenario = ts::begin(ADMIN);
    intent_escrow::init_for_testing(scenario.ctx());
    let mut clock = clock::create_for_testing(scenario.ctx());
    clock.set_for_testing(T0 * 1000);
    World { scenario, clock }
}

public fun setup_with(
    world: &mut World,
    origin: u64,
    rotation_delay: u64,
    grace: u64,
    min_stake: u64,
    bond: u64,
    cooldown: u64,
) {
    world.scenario.next_tx(ADMIN);
    let cap = world.scenario.take_from_sender<SetupCap>();
    let admin = intent_escrow::setup<STAKE>(
        cap, origin, SIGNERS, 3, rotation_delay, grace, min_stake, bond, cooldown,
        world.scenario.ctx(),
    );
    transfer::public_transfer(admin, ADMIN);
}

/// Set up, token and domain enabled, `SOLVER` registered with `MIN_STAKE`.
public fun new(): World {
    let mut world = published();
    world.setup_with(ORIGIN, ROTATION_DELAY, GRACE, MIN_STAKE, BOND, COOLDOWN);
    world.as_admin!(|cap, escrow| {
        intent_escrow::set_input_token<USDC, STAKE>(cap, escrow, true);
        intent_escrow::set_destination_domain(cap, escrow, DESTINATION, true);
    });
    world.register(SOLVER, MIN_STAKE);
    world
}

public fun end(world: World) {
    let World { scenario, clock } = world;
    clock.destroy_for_testing();
    scenario.end();
}

public fun scenario(world: &mut World): &mut Scenario { &mut world.scenario }

public fun clock(world: &World): &Clock { &world.clock }

public fun set_time(world: &mut World, seconds: u64) {
    world.clock.set_for_testing(seconds * 1000);
}

// === Access helpers ===

public macro fun as_admin($world: &mut World, $f: |&AdminCap, &mut Escrow<STAKE>|) {
    let world = $world;
    world.scenario().next_tx(admin());
    let cap = world.scenario().take_from_sender<AdminCap>();
    let mut escrow = world.scenario().take_shared<Escrow<STAKE>>();
    $f(&cap, &mut escrow);
    world.scenario().return_to_sender(cap);
    ts::return_shared(escrow);
}

public fun take_escrow(world: &World): Escrow<STAKE> { world.scenario.take_shared() }

public fun take_registry(world: &World): Registry<STAKE> { world.scenario.take_shared() }

public fun take_account(world: &World, solver: address): SolverAccount<STAKE> {
    let registry = world.take_registry();
    let account = world.take_account_with(&registry, solver);
    ts::return_shared(registry);
    account
}

public fun take_account_with(
    world: &World,
    registry: &Registry<STAKE>,
    solver: address,
): SolverAccount<STAKE> {
    world.scenario.take_shared_by_id(registry.account_address(solver).to_id())
}

public fun take_intent(world: &World, intent_id: vector<u8>): Intent<USDC, STAKE> {
    let escrow = world.take_escrow();
    let id = escrow.intent_address(intent_id).to_id();
    ts::return_shared(escrow);
    world.scenario.take_shared_by_id(id)
}

// === Registry actions ===

public fun register(world: &mut World, solver: address, stake: u64) {
    world.scenario.next_tx(solver);
    let mut registry = world.take_registry();
    let coin = coin::mint_for_testing<STAKE>(stake, world.scenario.ctx());
    registry.register(coin, world.scenario.ctx());
    ts::return_shared(registry);
}

public fun add_stake(world: &mut World, sender: address, solver: address, amount: u64) {
    world.scenario.next_tx(sender);
    let mut account = world.take_account(solver);
    let coin = coin::mint_for_testing<STAKE>(amount, world.scenario.ctx());
    account.add_stake(coin, world.scenario.ctx());
    ts::return_shared(account);
}

public fun request_withdrawal(world: &mut World, sender: address, solver: address, amount: u64) {
    world.scenario.next_tx(sender);
    let registry = world.take_registry();
    let mut account = world.take_account_with(&registry, solver);
    registry.request_withdrawal(&mut account, amount, &world.clock, world.scenario.ctx());
    ts::return_shared(account);
    ts::return_shared(registry);
}

public fun withdraw(world: &mut World, sender: address, solver: address): u64 {
    world.scenario.next_tx(sender);
    let mut account = world.take_account(solver);
    let coin = account.withdraw(&world.clock, world.scenario.ctx());
    ts::return_shared(account);
    coin.burn_for_testing()
}

// === Escrow actions ===

/// Opens a default order with this nonce: open deadline +10 min, fill deadline +1 h.
public fun open(world: &mut World, nonce: u64): vector<u8> {
    world.open_custom(AMOUNT, DESTINATION, output_token(), MIN_OUT, recipient(), @0x0, nonce, 600, 3600)
}

/// Deadlines are relative to the current time.
public fun open_custom(
    world: &mut World,
    amount: u64,
    destination: u64,
    output_token: vector<u8>,
    min_out: u64,
    recipient: vector<u8>,
    exclusive: address,
    nonce: u64,
    open_in: u64,
    fill_in: u64,
): vector<u8> {
    let now = world.clock.timestamp_ms() / 1000;
    world.open_absolute<USDC>(
        amount, destination, output_token, min_out, recipient, exclusive, nonce, now + open_in,
        now + fill_in,
    )
}

public fun open_absolute<T>(
    world: &mut World,
    amount: u64,
    destination: u64,
    output_token: vector<u8>,
    min_out: u64,
    recipient: vector<u8>,
    exclusive: address,
    nonce: u64,
    open_deadline: u64,
    fill_deadline: u64,
): vector<u8> {
    world.scenario.next_tx(USER);
    let mut escrow = world.take_escrow();
    let coin = coin::mint_for_testing<T>(amount, world.scenario.ctx());
    let id = escrow.open(
        coin, destination, output_token, min_out, recipient, exclusive, nonce, open_deadline,
        fill_deadline, &world.clock, world.scenario.ctx(),
    );
    ts::return_shared(escrow);
    id
}

public fun claim(world: &mut World, solver: address, intent_id: vector<u8>) {
    world.claim_with(solver, solver, intent_id)
}

public fun claim_with(world: &mut World, sender: address, owner: address, intent_id: vector<u8>) {
    world.scenario.next_tx(sender);
    let escrow = world.take_escrow();
    let registry = world.take_registry();
    let mut account = world.take_account_with(&registry, owner);
    let mut intent = world.take_intent_with(&escrow, intent_id);
    escrow.claim(&registry, &mut account, &mut intent, &world.clock, world.scenario.ctx());
    ts::return_shared(intent);
    ts::return_shared(account);
    ts::return_shared(registry);
    ts::return_shared(escrow);
}

fun take_intent_with(
    world: &World,
    escrow: &Escrow<STAKE>,
    intent_id: vector<u8>,
): Intent<USDC, STAKE> {
    world.scenario.take_shared_by_id(escrow.intent_address(intent_id).to_id())
}

/// A fill that satisfies the default order.
public fun good_fill(world: &mut World, intent_id: vector<u8>): Fill {
    world.fill(intent_id, DESTINATION, output_token(), MIN_OUT, recipient(), SOLVER, T0 + 60)
}

public fun fill(
    world: &mut World,
    intent_id: vector<u8>,
    destination: u64,
    output_token: vector<u8>,
    amount: u64,
    recipient: vector<u8>,
    solver: address,
    timestamp: u64,
): Fill {
    world.scenario.next_tx(STRANGER);
    let escrow = world.take_escrow();
    let escrow_address = object::id_address(&escrow);
    ts::return_shared(escrow);
    attestation::new_fill(
        intent_id, escrow_address, destination, filled(0xF6), output_token, amount, recipient,
        solver, timestamp,
    )
}

/// Signatures by the committee members at `members` over the fill, for the default domain.
public fun sign(fill: &Fill, members: vector<u64>): vector<vector<u8>> {
    sign_message(&attestation::fill_message(ORIGIN, fill), members)
}

public fun sign_message(message: &vector<u8>, members: vector<u64>): vector<vector<u8>> {
    members.map!(|i| {
        let keys = KEYS;
        ecdsa_k1::secp256k1_sign(&keys[i], message, 0, true)
    })
}

/// Submitted by a stranger: settlement is permissionless.
public fun settle(
    world: &mut World,
    owner: address,
    intent_id: vector<u8>,
    fill: Fill,
    signatures: vector<vector<u8>>,
) {
    world.scenario.next_tx(STRANGER);
    let escrow = world.take_escrow();
    let mut account = world.take_account(owner);
    let mut intent = world.take_intent_with(&escrow, intent_id);
    escrow.settle(&mut account, &mut intent, fill, signatures, world.scenario.ctx());
    ts::return_shared(intent);
    ts::return_shared(account);
    ts::return_shared(escrow);
}

public fun report(
    world: &mut World,
    owner: address,
    intent_id: vector<u8>,
    fill: Fill,
    signatures: vector<vector<u8>>,
) {
    world.scenario.next_tx(STRANGER);
    let escrow = world.take_escrow();
    let mut account = world.take_account(owner);
    let mut intent = world.take_intent_with(&escrow, intent_id);
    escrow.report_invalid_fill(&mut account, &mut intent, fill, signatures, world.scenario.ctx());
    ts::return_shared(intent);
    ts::return_shared(account);
    ts::return_shared(escrow);
}

public fun refund(world: &mut World, intent_id: vector<u8>) {
    world.scenario.next_tx(STRANGER);
    let mut intent = world.take_intent(intent_id);
    intent.refund(&world.clock, world.scenario.ctx());
    ts::return_shared(intent);
}

public fun refund_claimed(world: &mut World, owner: address, intent_id: vector<u8>) {
    world.scenario.next_tx(STRANGER);
    let escrow = world.take_escrow();
    let mut account = world.take_account(owner);
    let mut intent = world.take_intent_with(&escrow, intent_id);
    escrow.refund_claimed(&mut account, &mut intent, &world.clock, world.scenario.ctx());
    ts::return_shared(intent);
    ts::return_shared(account);
    ts::return_shared(escrow);
}

public fun cancel(world: &mut World, sender: address, intent_id: vector<u8>) {
    world.scenario.next_tx(sender);
    let mut intent = world.take_intent(intent_id);
    intent.cancel(world.scenario.ctx());
    ts::return_shared(intent);
}

// === Observations ===

/// Burns every `T` coin `owner` received so far and returns their total value.
public fun collect<T>(world: &mut World, owner: address): u64 {
    world.scenario.next_tx(owner);
    let mut total = 0;
    world.scenario.ids_for_sender<Coin<T>>().do!(|id| {
        total = total + world.scenario.take_from_sender_by_id<Coin<T>>(id).burn_for_testing();
    });
    total
}

/// Status, escrowed coins and bond of an intent.
public fun intent_state(world: &mut World, intent_id: vector<u8>): (u8, u64, u64) {
    world.scenario.next_tx(STRANGER);
    let intent = world.take_intent(intent_id);
    let (status, escrowed, bonded) = (intent.status(), intent.escrowed(), intent.bonded());
    ts::return_shared(intent);
    (status, escrowed, bonded)
}

/// Free, locked and pending stake of a solver.
public fun stake_state(world: &mut World, solver: address): (u64, u64, u64) {
    world.scenario.next_tx(STRANGER);
    let account = world.take_account(solver);
    let (free, locked, pending) =
        (account.free_stake(), account.locked(), account.pending_withdrawal());
    ts::return_shared(account);
    (free, locked, pending)
}

public fun discard<T>(value: T) { destroy(value) }
