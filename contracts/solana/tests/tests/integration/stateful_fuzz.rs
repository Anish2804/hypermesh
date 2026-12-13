//! Stateful, model-based fuzzing of escrow + registry (the documented Trident equivalent, ADR-0020).
//!
//! proptest generates random action sequences (open / claim / settle / forged and replayed
//! attestations / reports / refunds / cancels / pauses / solver stake moves / time warps). A
//! reference model predicts whether each action must succeed; every step asserts that prediction
//! against the chain and then checks the protocol invariants (docs/specs/invariants.md):
//! INV-1 solvency, INV-2 single terminal state, INV-3 no early refund, INV-4 no replay/forgery,
//! INV-5 bond conservation, INV-6 no fund creation.
//! Cases: `PROPTEST_CASES` (default 64 locally; CI uses 1,000), up to 48 steps each.
use hm_solana_tests::*;
use proptest::prelude::*;
use solana_keypair::Keypair;
use solana_signer::Signer;
use std::sync::OnceLock;

const N_SOLVERS: usize = 3;
const MAX_STEPS: usize = 48;

#[derive(Debug, Clone)]
enum Action {
    Open {
        amount: u64,
        window: i64,
        exclusive: Option<usize>,
    },
    Claim {
        i: usize,
        s: usize,
    },
    Settle {
        i: usize,
        k: usize,
        extra: u64,
    },
    SettleBadTerms {
        i: usize,
        which: u8,
    },
    ReplayAttestation {
        a: usize,
        b: usize,
    },
    ReportInvalid {
        i: usize,
    },
    Refund {
        i: usize,
    },
    RefundClaimed {
        i: usize,
    },
    Cancel {
        i: usize,
    },
    Warp {
        dt: i64,
    },
    RequestWithdrawal {
        s: usize,
        amount: u64,
    },
    Withdraw {
        s: usize,
    },
    TopUp {
        s: usize,
        amount: u64,
    },
    Pause {
        on: bool,
    },
}

fn action() -> impl Strategy<Value = Action> {
    prop_oneof![
        4 => (1u64..=10_000_000_000, 60i64..=6 * 3600, prop::option::weighted(0.2, 0usize..N_SOLVERS))
            .prop_map(|(amount, window, exclusive)| Action::Open { amount, window, exclusive }),
        4 => (any::<usize>(), 0usize..N_SOLVERS).prop_map(|(i, s)| Action::Claim { i, s }),
        3 => (any::<usize>(), 1usize..=5, 0u64..1000).prop_map(|(i, k, extra)| Action::Settle { i, k, extra }),
        1 => (any::<usize>(), 0u8..5).prop_map(|(i, which)| Action::SettleBadTerms { i, which }),
        1 => (any::<usize>(), any::<usize>()).prop_map(|(a, b)| Action::ReplayAttestation { a, b }),
        1 => any::<usize>().prop_map(|i| Action::ReportInvalid { i }),
        2 => any::<usize>().prop_map(|i| Action::Refund { i }),
        2 => any::<usize>().prop_map(|i| Action::RefundClaimed { i }),
        1 => any::<usize>().prop_map(|i| Action::Cancel { i }),
        3 => (1i64..=3 * 3600).prop_map(|dt| Action::Warp { dt }),
        1 => (0usize..N_SOLVERS, 0u64..=3 * MIN_STAKE).prop_map(|(s, amount)| Action::RequestWithdrawal { s, amount }),
        1 => (0usize..N_SOLVERS).prop_map(|s| Action::Withdraw { s }),
        1 => (0usize..N_SOLVERS, 1u64..=MIN_STAKE).prop_map(|(s, amount)| Action::TopUp { s, amount }),
        1 => any::<bool>().prop_map(|on| Action::Pause { on }),
    ]
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum St {
    Open,
    Claimed(usize),
    Settled,
    Refunded,
    Cancelled,
}

#[derive(Clone, Default, Debug)]
struct MSolver {
    stake: u64,
    locked: u64,
    pending: u64,
    withdrawable_at: i64,
}

struct World {
    env: Env,
    solvers: Vec<Keypair>,
    payout: Vec<Pubkey>,
    stake_tokens: Vec<Pubkey>,
}

/// Built once: base fixture plus two more registered solvers with input-mint payout accounts.
fn base() -> &'static World {
    static BASE: OnceLock<World> = OnceLock::new();
    BASE.get_or_init(|| {
        let mut env = Env::new();
        let mut solvers = vec![env.solver.insecure_clone()];
        let mut payout = vec![env.solver_token];
        let mut stake_tokens = vec![env.solver_stake_token];
        for _ in 1..N_SOLVERS {
            let k = Keypair::new();
            env.svm.airdrop(&k.pubkey(), 100_000_000_000).unwrap();
            let st = env.create_token_account(&env.stake_mint.clone(), &k.pubkey());
            env.mint_to(&env.stake_mint.clone(), &st, 10 * MIN_STAKE);
            let ix = env.ix_register(&k.pubkey(), &st, 2 * MIN_STAKE);
            env.send(&[ix], &[&k]).unwrap();
            payout.push(env.create_token_account(&env.mint.clone(), &k.pubkey()));
            stake_tokens.push(st);
            solvers.push(k);
        }
        World {
            env,
            solvers,
            payout,
            stake_tokens,
        }
    })
}

struct Run {
    env: Env,
    solvers: Vec<Keypair>,
    payout: Vec<Pubkey>,
    stake_tokens: Vec<Pubkey>,
    intents: Vec<(Order, [u8; 32], St)>,
    ms: Vec<MSolver>,
    paused: bool,
    open_sum: u64,
    supply_in: u64,
    supply_stake: u64,
}

impl Run {
    fn new() -> Self {
        let b = base();
        let env = b.env.fork();
        let ms = b
            .solvers
            .iter()
            .map(|k| {
                let s = env.solver_info(&k.pubkey());
                MSolver {
                    stake: s.stake,
                    locked: s.locked,
                    pending: s.pending_withdrawal,
                    withdrawable_at: s.withdrawable_at,
                }
            })
            .collect();
        let (supply_in, supply_stake) = (
            env.total_supply(&env.mint),
            env.total_supply(&env.stake_mint),
        );
        Run {
            env,
            solvers: b.solvers.iter().map(|k| k.insecure_clone()).collect(),
            payout: b.payout.clone(),
            stake_tokens: b.stake_tokens.clone(),
            intents: vec![],
            ms,
            paused: false,
            open_sum: 0,
            supply_in,
            supply_stake,
        }
    }

    fn pick(&self, i: usize) -> Option<usize> {
        (!self.intents.is_empty()).then(|| i % self.intents.len())
    }

    fn fill_for(&self, idx: usize, solver: Pubkey) -> Fill {
        let (o, id, _) = &self.intents[idx];
        Fill {
            intent_id: *id,
            escrow: ESCROW,
            destination_domain: o.destination_domain,
            destination_tx_ref: keccak_any(id),
            output_token: o.output_token,
            output_amount: o.min_output_amount,
            recipient: o.recipient,
            solver,
            fill_timestamp: self.env.now().min(o.fill_deadline) as u64,
        }
    }

    fn step(&mut self, a: &Action) -> Result<(), TestCaseError> {
        let now = self.env.now();
        let relayer = self.env.relayer.insecure_clone();
        let (expect, res): (bool, Option<TxResult>) = match *a {
            Action::Open {
                amount,
                window,
                exclusive,
            } => {
                let mut o = self.env.order(amount);
                o.fill_deadline = now + window;
                o.open_deadline = now + 60.min(window);
                o.exclusive_solver = exclusive
                    .map(|s| self.solvers[s].pubkey())
                    .unwrap_or_default();
                let id = self.env.id_of(&o);
                let user = self.env.user.insecure_clone();
                let ix = self
                    .env
                    .ix_open(&relayer.pubkey(), &o, id, &self.env.user_token.clone());
                let r = self.env.send(&[ix], &[&relayer, &user]);
                let ok = !self.paused;
                if r.is_ok() {
                    self.intents.push((o, id, St::Open));
                    self.open_sum += amount;
                }
                (ok, Some(r))
            }
            Action::Claim { i, s } => match self.pick(i) {
                None => (true, None),
                Some(idx) => {
                    let (o, id, st) = self.intents[idx];
                    let m = &self.ms[s];
                    let ok = !self.paused
                        && st == St::Open
                        && now <= o.fill_deadline
                        && (o.exclusive_solver == Pubkey::default()
                            || o.exclusive_solver == self.solvers[s].pubkey())
                        && m.stake >= MIN_STAKE
                        && m.stake - m.locked >= BOND;
                    let k = self.solvers[s].insecure_clone();
                    let r = self.env.claim_as(&k, &id);
                    if r.is_ok() {
                        self.intents[idx].2 = St::Claimed(s);
                        self.ms[s].locked += BOND;
                    }
                    (ok, Some(r))
                }
            },
            Action::Settle { i, k, extra } => match self.pick(i) {
                None => (true, None),
                Some(idx) => {
                    let (o, _, st) = self.intents[idx];
                    let St::Claimed(s) = st else {
                        return Ok(()); // settle of a non-claimed intent is covered by SettleBadTerms/Replay
                    };
                    let mut f = self.fill_for(idx, self.solvers[s].pubkey());
                    f.output_amount = f.output_amount.saturating_add(extra);
                    let sigs = attest_with(&self.env.attesters[..k], &f, ORIGIN);
                    let ix = self
                        .env
                        .ix_settle(&relayer.pubkey(), &o, &f, sigs, &self.payout[s]);
                    let r = self.env.send(&[ix], &[&relayer]);
                    if r.is_ok() {
                        self.intents[idx].2 = St::Settled;
                        self.open_sum -= o.input_amount;
                        self.ms[s].locked -= BOND;
                    }
                    (k >= THRESHOLD as usize, Some(r))
                }
            },
            Action::SettleBadTerms { i, which } => match self.pick(i) {
                None => (true, None),
                Some(idx) => {
                    let (o, _, st) = self.intents[idx];
                    let s = match st {
                        St::Claimed(s) => s,
                        _ => 0,
                    };
                    let mut f = self.fill_for(idx, self.solvers[s].pubkey());
                    match which {
                        0 => f.destination_domain ^= 1,
                        1 => f.output_token[0] ^= 1,
                        2 => f.recipient[0] ^= 1,
                        3 => f.output_amount = o.min_output_amount - 1,
                        _ => f.fill_timestamp = o.fill_deadline as u64 + 1,
                    }
                    let sigs = self.env.attest(&f, N_ATTESTERS);
                    let payout = self.payout[s];
                    if matches!(st, St::Claimed(_)) {
                        let ix = self.env.ix_settle(&relayer.pubkey(), &o, &f, sigs, &payout);
                        (false, Some(self.env.send(&[ix], &[&relayer])))
                    } else {
                        (true, None)
                    }
                }
            },
            Action::ReplayAttestation { a, b } => {
                let (Some(ia), Some(ib)) = (self.pick(a), self.pick(b)) else {
                    return Ok(());
                };
                if ia == ib {
                    return Ok(());
                }
                let (ob, _, stb) = self.intents[ib];
                let St::Claimed(sb) = stb else { return Ok(()) };
                // a full, valid attestation of intent A's fill, presented to settle intent B
                let fa = self.fill_for(ia, self.solvers[sb].pubkey());
                let sigs = self.env.attest(&fa, N_ATTESTERS);
                let ix = self
                    .env
                    .ix_settle(&relayer.pubkey(), &ob, &fa, sigs, &self.payout[sb]);
                (false, Some(self.env.send(&[ix], &[&relayer])))
            }
            Action::ReportInvalid { i } => match self.pick(i) {
                None => (true, None),
                Some(idx) => {
                    let (o, _, st) = self.intents[idx];
                    let St::Claimed(s) = st else { return Ok(()) };
                    let mut f = self.fill_for(idx, self.solvers[s].pubkey());
                    f.output_amount = o.min_output_amount - 1;
                    let sigs = self.env.attest(&f, THRESHOLD as usize);
                    let ix = self
                        .env
                        .ix_report_invalid_fill(&relayer.pubkey(), &o, &f, sigs);
                    let r = self.env.send(&[ix], &[&relayer]);
                    if r.is_ok() {
                        self.slash(idx, s);
                    }
                    (true, Some(r))
                }
            },
            Action::Refund { i } => match self.pick(i) {
                None => (true, None),
                Some(idx) => {
                    let (o, _, st) = self.intents[idx];
                    let ok = st == St::Open && now > o.fill_deadline;
                    let ix =
                        self.env
                            .ix_refund(&relayer.pubkey(), &o, &self.env.user_token.clone());
                    let r = self.env.send(&[ix], &[&relayer]);
                    if r.is_ok() {
                        self.intents[idx].2 = St::Refunded;
                        self.open_sum -= o.input_amount;
                    }
                    (ok, Some(r))
                }
            },
            Action::RefundClaimed { i } => match self.pick(i) {
                None => (true, None),
                Some(idx) => {
                    let (o, _, st) = self.intents[idx];
                    let St::Claimed(s) = st else { return Ok(()) };
                    let ok = now > o.fill_deadline + GRACE;
                    let ix = self.env.ix_refund_claimed(&relayer.pubkey(), &o);
                    let r = self.env.send(&[ix], &[&relayer]);
                    if r.is_ok() {
                        self.slash(idx, s);
                    }
                    (ok, Some(r))
                }
            },
            Action::Cancel { i } => match self.pick(i) {
                None => (true, None),
                Some(idx) => {
                    let (o, _, st) = self.intents[idx];
                    let user = self.env.user.insecure_clone();
                    let ix = self
                        .env
                        .ix_cancel(&user.pubkey(), &o, &self.env.user_token.clone());
                    let r = self.env.send(&[ix], &[&user]);
                    if r.is_ok() {
                        self.intents[idx].2 = St::Cancelled;
                        self.open_sum -= o.input_amount;
                    }
                    (st == St::Open, Some(r))
                }
            },
            Action::Warp { dt } => {
                self.env.warp_by(dt);
                (true, None)
            }
            Action::RequestWithdrawal { s, amount } => {
                let k = self.solvers[s].insecure_clone();
                let ix = self.env.ix_request_withdrawal(&k.pubkey(), amount);
                let r = self.env.send(&[ix], &[&k]);
                let m = &mut self.ms[s];
                let ok = amount > 0 && amount <= m.stake - m.locked;
                if r.is_ok() {
                    m.stake -= amount;
                    m.pending += amount;
                    m.withdrawable_at = now + COOLDOWN;
                }
                (ok, Some(r))
            }
            Action::Withdraw { s } => {
                let k = self.solvers[s].insecure_clone();
                let ix = self.env.ix_withdraw(&k.pubkey(), &self.stake_tokens[s]);
                let r = self.env.send(&[ix], &[&k]);
                let m = &mut self.ms[s];
                let ok = m.pending > 0 && now >= m.withdrawable_at;
                if r.is_ok() {
                    m.pending = 0;
                }
                (ok, Some(r))
            }
            Action::TopUp { s, amount } => {
                let k = self.solvers[s].insecure_clone();
                let st = self.stake_tokens[s];
                self.env.mint_to(&self.env.stake_mint.clone(), &st, amount);
                self.supply_stake += amount;
                let ix = self.env.ix_add_stake(&k.pubkey(), &st, amount);
                let r = self.env.send(&[ix], &[&k]);
                if r.is_ok() {
                    self.ms[s].stake += amount;
                }
                (true, Some(r))
            }
            Action::Pause { on } => {
                let admin = self.env.admin.insecure_clone();
                let ix = self.env.ix_admin(
                    &admin.pubkey(),
                    intent_escrow::instruction::SetPaused { paused: on },
                );
                let r = self.env.send(&[ix], &[&admin]);
                if r.is_ok() {
                    self.paused = on;
                }
                (true, Some(r))
            }
        };
        if let Some(r) = res {
            prop_assert_eq!(
                r.is_ok(),
                expect,
                "model/chain disagree on {:?}: {:?}",
                a,
                r.as_ref()
                    .err()
                    .map(|f| (f.err.clone(), f.meta.logs.join("\n")))
            );
        }
        self.check_invariants()
    }

    fn slash(&mut self, idx: usize, s: usize) {
        let amount = self.intents[idx].0.input_amount;
        self.intents[idx].2 = St::Refunded;
        self.open_sum -= amount;
        self.ms[s].locked -= BOND;
        self.ms[s].stake -= BOND;
    }

    fn check_invariants(&self) -> Result<(), TestCaseError> {
        let env = &self.env;
        // INV-1 solvency
        prop_assert_eq!(
            env.balance(&vault_pda(&env.mint)),
            self.open_sum,
            "vault != open sum"
        );
        prop_assert_eq!(
            env.mint_config().escrowed,
            self.open_sum,
            "escrowed != open sum"
        );
        // INV-2/3 status matches the model (no early refund, single terminal state)
        for (o, id, st) in &self.intents {
            let chain = env.intent(id);
            let expected = match st {
                St::Open => (IntentStatus::Open, Pubkey::default()),
                St::Claimed(s) => (IntentStatus::Claimed, self.solvers[*s].pubkey()),
                St::Settled => (IntentStatus::Settled, chain.solver),
                St::Refunded => (IntentStatus::Refunded, chain.solver),
                St::Cancelled => (IntentStatus::Cancelled, Pubkey::default()),
            };
            prop_assert_eq!(
                (chain.status, chain.solver),
                expected,
                "intent {:?}",
                o.nonce
            );
        }
        // INV-5 bond conservation
        let mut held = 0u64;
        let mut locked = 0u64;
        for (k, m) in self.solvers.iter().zip(&self.ms) {
            let c = env.solver_info(&k.pubkey());
            prop_assert_eq!(
                (c.stake, c.locked, c.pending_withdrawal),
                (m.stake, m.locked, m.pending)
            );
            prop_assert!(c.locked <= c.stake);
            held += c.stake + c.pending_withdrawal;
            locked += c.locked;
        }
        prop_assert_eq!(
            env.balance(&registry_vault_pda()),
            held,
            "registry vault != stakes"
        );
        let claimed = self
            .intents
            .iter()
            .filter(|(_, _, s)| matches!(s, St::Claimed(_)))
            .count() as u64;
        prop_assert_eq!(locked, claimed * BOND, "locked != active bonds");
        // INV-6 no creation or loss (supply only changes through our own mint_to calls)
        prop_assert_eq!(env.total_supply(&env.mint), self.supply_in);
        prop_assert_eq!(env.total_supply(&env.stake_mint), self.supply_stake);
        Ok(())
    }
}

proptest! {
    #![proptest_config(ProptestConfig {
        cases: std::env::var("PROPTEST_CASES").ok().and_then(|v| v.parse().ok()).unwrap_or(64),
        max_shrink_iters: 256,
        failure_persistence: None,
        ..ProptestConfig::default()
    })]

    #[test]
    fn escrow_and_registry_match_model(actions in prop::collection::vec(action(), 1..=MAX_STEPS)) {
        let mut run = Run::new();
        for a in &actions {
            run.step(a)?;
        }
    }
}
