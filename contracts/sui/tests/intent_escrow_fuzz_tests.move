/// Random walks over the intent lifecycle, checked against a reference model after every step.
///
/// Move tests can't catch an abort, so (unlike the Solana fuzz) illegal actions are skipped
/// rather than attempted; the negative tests cover each of them.
#[test_only]
module hypermesh::intent_escrow_fuzz_tests;

use hypermesh::fixture::{
    Self, World, USDC, STAKE, sign, solver, solver2, user, amount, min_out, min_stake, bond, grace,
    t0, destination, output_token, recipient,
};

const STEPS: u64 = 30;
const FILL_WINDOW: u64 = 3600;

public struct Model has drop {
    ids: vector<vector<u8>>,
    /// 0 Open, 1 Claimed, 2 Settled, 3 Refunded, 4 Cancelled.
    status: vector<u8>,
    deadline: vector<u64>,
    claimer: vector<address>,
    now: u64,
    /// Per solver (0 = solver, 1 = solver2).
    free: vector<u64>,
    locked: vector<u64>,
    earned: vector<u64>,
    /// Running totals received by the user.
    refunded: u64,
    compensation: u64,
}

/// xorshift64*
fun next(state: &mut u64): u64 {
    let mut x = *state;
    x = x ^ (x >> 12);
    x = x ^ (x << 25);
    x = x ^ (x >> 27);
    *state = x;
    (((x as u128) * 0x2545F4914F6CDD1D) >> 32 & 0xffffffff) as u64
}

fun index_of(who: address): u64 { if (who == solver()) 0 else 1 }

#[random_test]
fun random_lifecycles_match_model(seed: u64) {
    let mut rng = seed | 1;
    let mut w = fixture::new();
    w.register(solver2(), min_stake());
    let mut m = Model {
        ids: vector[], status: vector[], deadline: vector[], claimer: vector[], now: t0(),
        free: vector[min_stake(), min_stake()], locked: vector[0, 0], earned: vector[0, 0],
        refunded: 0, compensation: 0,
    };
    STEPS.do!(|step| {
        let action = next(&mut rng) % 9;
        if (action <= 1 || m.ids.is_empty()) {
            m.ids.push_back(w.open(step));
            m.status.push_back(0);
            let deadline = m.now + FILL_WINDOW;
            m.deadline.push_back(deadline);
            m.claimer.push_back(@0x0);
        } else {
            let i = next(&mut rng) % m.ids.length();
            step_intent(&mut w, &mut m, i, action, next(&mut rng));
        };
        check(&mut w, &mut m);
    });
    w.end();
}

fun step_intent(w: &mut World, m: &mut Model, i: u64, action: u64, random: u64) {
    let id = m.ids[i];
    let status = m.status[i];
    let deadline = m.deadline[i];
    if (action == 2 || action == 3) {
        let who = if (random % 2 == 0) solver() else solver2();
        let k = index_of(who);
        let bonded_enough = m.free[k] >= bond() && m.free[k] + m.locked[k] >= min_stake();
        if (status == 0 && m.now <= deadline && bonded_enough) {
            w.claim(who, id);
            *&mut m.status[i] = 1;
            *&mut m.claimer[i] = who;
            *&mut m.free[k] = m.free[k] - bond();
            *&mut m.locked[k] = m.locked[k] + bond();
        }
    } else if (action == 4 && status == 1) {
        let who = m.claimer[i];
        let k = index_of(who);
        let fill = w.fill(
            id, destination(), output_token(), min_out() + random, recipient(), who, deadline,
        );
        w.settle(who, id, fill, sign(&fill, vector[1, 2, 3]));
        *&mut m.status[i] = 2;
        *&mut m.free[k] = m.free[k] + bond();
        *&mut m.locked[k] = m.locked[k] - bond();
        *&mut m.earned[k] = m.earned[k] + amount();
    } else if (action == 5 && status == 1) {
        let who = m.claimer[i];
        let fill = w.fill(
            id, destination(), output_token(), random % min_out(), recipient(), who, deadline,
        );
        w.report(who, id, fill, sign(&fill, vector[0, 1, 4]));
        slashed(m, i);
    } else if (action == 6 && status == 0) {
        w.cancel(user(), id);
        *&mut m.status[i] = 4;
        m.refunded = m.refunded + amount();
    } else if (action == 7) {
        if (status == 0 && m.now > deadline) {
            w.refund(id);
            *&mut m.status[i] = 3;
            m.refunded = m.refunded + amount();
        } else if (status == 1 && m.now > deadline + grace()) {
            w.refund_claimed(m.claimer[i], id);
            slashed(m, i);
        }
    } else if (action == 8) {
        // At least 1 s: the framework adds 1 ms per transaction to its own clock (under 1 s in a
        // whole run), so a zero step would move time backwards and abort in the test clock.
        m.now = m.now + 1 + random % 3000;
        w.set_time(m.now);
    }
}

fun slashed(m: &mut Model, i: u64) {
    let k = index_of(m.claimer[i]);
    *&mut m.status[i] = 3;
    *&mut m.locked[k] = m.locked[k] - bond();
    m.refunded = m.refunded + amount();
    m.compensation = m.compensation + bond();
}

/// INV-1/2: each intent holds exactly its input while live and nothing afterwards.
/// INV-5/6: stakes, bonds and payouts equal the model, so no coin is created or lost.
fun check(w: &mut World, m: &mut Model) {
    let mut bonds = 0;
    m.ids.length().do!(|i| {
        let (status, escrowed, bonded) = w.intent_state(m.ids[i]);
        assert!(status == m.status[i]);
        assert!(escrowed == if (status <= 1) amount() else 0);
        assert!(bonded == if (status == 1) bond() else 0);
        bonds = bonds + bonded;
    });
    assert!(bonds == m.locked[0] + m.locked[1]);
    vector[solver(), solver2()].do!(|who| {
        let k = index_of(who);
        let (free, locked, pending) = w.stake_state(who);
        assert!(free == m.free[k] && locked == m.locked[k] && pending == 0);
        assert!(w.collect<USDC>(who) == m.earned[k]);
        *&mut m.earned[k] = 0;
    });
    assert!(w.collect<USDC>(user()) == m.refunded);
    assert!(w.collect<STAKE>(user()) == m.compensation);
    m.refunded = 0;
    m.compensation = 0;
}
