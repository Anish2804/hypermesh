//! Negative tests: every constraint of every escrow instruction (checklist in
//! docs/security/solana-account-validation.md references these test names).
use anchor_lang::error::ErrorCode as AE;
use hm_solana_tests::*;
use solana_keypair::Keypair;
use solana_signer::Signer;

fn try_open(env: &mut Env, o: &Order) -> TxResult {
    let id = env.id_of(o);
    let (relayer, user) = (env.relayer.insecure_clone(), env.user.insecure_clone());
    let ix = env.ix_open(&relayer.pubkey(), o, id, &env.user_token.clone());
    env.send(&[ix], &[&relayer, &user])
}

fn funded(env: &mut Env) -> Keypair {
    let k = Keypair::new();
    env.svm.airdrop(&k.pubkey(), 10_000_000_000).unwrap();
    k
}

// ------------------------------------------------------------------ initialize

#[test]
fn initialize_rejects_non_upgrade_authority() {
    let mut env = Env::deploy_only(false);
    let mallory = funded(&mut env);
    let committee: Vec<[u8; 20]> = env.attesters.iter().map(|a| a.addr).collect();
    let ix = env.ix_escrow_initialize(
        &mallory.pubkey(),
        ORIGIN,
        committee,
        THRESHOLD,
        ROTATION_DELAY,
        GRACE,
    );
    assert_err(
        env.send(&[ix], &[&mallory]),
        EscrowError::NotUpgradeAuthority,
    );
    let ix = env.ix_registry_initialize(&mallory.pubkey(), MIN_STAKE, BOND, COOLDOWN);
    assert_err(
        env.send(&[ix], &[&mallory]),
        RegistryError::NotUpgradeAuthority,
    );
}

#[test]
fn initialize_rejects_when_program_is_immutable() {
    let mut env = Env::deploy_only(false);
    set_upgrade_authority(&mut env.svm, &ESCROW, None);
    let admin = env.admin.insecure_clone();
    let committee: Vec<[u8; 20]> = env.attesters.iter().map(|a| a.addr).collect();
    let ix = env.ix_escrow_initialize(
        &admin.pubkey(),
        ORIGIN,
        committee,
        THRESHOLD,
        ROTATION_DELAY,
        GRACE,
    );
    assert_err(env.send(&[ix], &[&admin]), EscrowError::NotUpgradeAuthority);
}

#[test]
fn initialize_validates_parameters() {
    let mut env = Env::deploy_only(false);
    let admin = env.admin.insecure_clone();
    let c: Vec<[u8; 20]> = env.attesters.iter().map(|a| a.addr).collect();
    type Case = (u64, Vec<[u8; 20]>, u8, i64, i64, EscrowError);
    let cases: Vec<Case> = vec![
        (
            0,
            c.clone(),
            3,
            ROTATION_DELAY,
            GRACE,
            EscrowError::InvalidConfig,
        ),
        (
            ORIGIN,
            c.clone(),
            3,
            3599,
            GRACE,
            EscrowError::InvalidConfig,
        ),
        (
            ORIGIN,
            c.clone(),
            3,
            30 * 86400 + 1,
            GRACE,
            EscrowError::InvalidConfig,
        ),
        (
            ORIGIN,
            c.clone(),
            3,
            ROTATION_DELAY,
            599,
            EscrowError::InvalidConfig,
        ),
        (
            ORIGIN,
            c.clone(),
            3,
            ROTATION_DELAY,
            7 * 86400 + 1,
            EscrowError::InvalidConfig,
        ),
        (
            ORIGIN,
            vec![],
            0,
            ROTATION_DELAY,
            GRACE,
            EscrowError::InvalidCommittee,
        ),
        (
            ORIGIN,
            c.clone(),
            2,
            ROTATION_DELAY,
            GRACE,
            EscrowError::InvalidCommittee,
        ), // 2 of 5 is not a majority
        (
            ORIGIN,
            c.clone(),
            6,
            ROTATION_DELAY,
            GRACE,
            EscrowError::InvalidCommittee,
        ),
        (
            ORIGIN,
            c.iter().rev().cloned().collect(),
            3,
            ROTATION_DELAY,
            GRACE,
            EscrowError::InvalidCommittee,
        ),
        (
            ORIGIN,
            vec![c[0], c[0], c[1]],
            2,
            ROTATION_DELAY,
            GRACE,
            EscrowError::InvalidCommittee,
        ),
        (
            ORIGIN,
            vec![[0u8; 20], c[0], c[1]],
            2,
            ROTATION_DELAY,
            GRACE,
            EscrowError::InvalidCommittee,
        ),
        (
            ORIGIN,
            make_attesters(17, 9).iter().map(|a| a.addr).collect(),
            9,
            ROTATION_DELAY,
            GRACE,
            EscrowError::InvalidCommittee,
        ),
    ];
    for (origin, signers, t, delay, grace, err) in cases {
        let ix = env.ix_escrow_initialize(&admin.pubkey(), origin, signers, t, delay, grace);
        assert_err(env.send(&[ix], &[&admin]), err);
    }
}

#[test]
fn initialize_cannot_run_twice() {
    let mut env = Env::new();
    let admin = env.admin.insecure_clone();
    let c: Vec<[u8; 20]> = env.attesters.iter().map(|a| a.addr).collect();
    let ix = env.ix_escrow_initialize(&admin.pubkey(), ORIGIN, c, THRESHOLD, ROTATION_DELAY, GRACE);
    assert_fails(env.send(&[ix], &[&admin]));
}

// ------------------------------------------------------------------ admin

#[test]
fn admin_instructions_reject_non_admin() {
    let mut env = Env::new();
    let m = funded(&mut env);
    let ix = env.ix_admin(
        &m.pubkey(),
        intent_escrow::instruction::SetPaused { paused: true },
    );
    assert_err(env.send(&[ix], &[&m]), EscrowError::NotAdmin);
    let ix = env.ix_admin(
        &m.pubkey(),
        intent_escrow::instruction::ProposeAdmin {
            new_admin: m.pubkey(),
        },
    );
    assert_err(env.send(&[ix], &[&m]), EscrowError::NotAdmin);
    let ix = env.ix_set_input_mint(&m.pubkey(), &env.mint.clone(), false);
    assert_err(env.send(&[ix], &[&m]), EscrowError::NotAdmin);
    let ix = env.ix_set_domain(&m.pubkey(), SUI_TESTNET, false);
    assert_err(env.send(&[ix], &[&m]), EscrowError::NotAdmin);
    let ix = env.ix_admin(&m.pubkey(), intent_escrow::instruction::CancelCommittee {});
    assert_err(env.send(&[ix], &[&m]), EscrowError::NotAdmin);
}

#[test]
fn admin_transfer_is_two_step() {
    let mut env = Env::new();
    let admin = env.admin.insecure_clone();
    let next = funded(&mut env);
    let m = funded(&mut env);
    let ix = env.ix_admin(
        &admin.pubkey(),
        intent_escrow::instruction::ProposeAdmin {
            new_admin: next.pubkey(),
        },
    );
    env.send(&[ix], &[&admin]).unwrap();
    assert_eq!(
        env.escrow_config().admin,
        admin.pubkey(),
        "unchanged until accepted"
    );
    let ix = env.ix_accept_admin(&m.pubkey());
    assert_err(env.send(&[ix], &[&m]), EscrowError::NotPendingAdmin);
    let ix = env.ix_accept_admin(&next.pubkey());
    env.send(&[ix], &[&next]).unwrap();
    assert_eq!(env.escrow_config().admin, next.pubkey());
    let ix = env.ix_admin(
        &admin.pubkey(),
        intent_escrow::instruction::SetPaused { paused: true },
    );
    assert_err(env.send(&[ix], &[&admin]), EscrowError::NotAdmin);
}

#[test]
fn set_domain_rejects_zero() {
    let mut env = Env::new();
    let admin = env.admin.insecure_clone();
    let ix = env.ix_set_domain(&admin.pubkey(), 0, true);
    assert_err(env.send(&[ix], &[&admin]), EscrowError::InvalidConfig);
}

// ------------------------------------------------------------------ open

#[test]
fn open_rejects_invalid_orders() {
    let mut env = Env::new();
    let now = env.now();
    type Mutate = fn(&mut Order, i64);
    let cases: Vec<(Mutate, EscrowError)> = vec![
        (|o, _| o.input_amount = 0, EscrowError::ZeroAmount),
        (|o, _| o.min_output_amount = 0, EscrowError::ZeroAmount),
        (|o, _| o.recipient = [0; 32], EscrowError::ZeroAddress),
        (|o, _| o.output_token = [0; 32], EscrowError::ZeroAddress),
        (
            |o, n| o.open_deadline = n - 1,
            EscrowError::OpenDeadlinePassed,
        ),
        (
            |o, n| {
                o.open_deadline = n;
                o.fill_deadline = n
            },
            EscrowError::InvalidFillDeadline,
        ),
        (
            |o, n| o.fill_deadline = n + 7 * 86400 + 1,
            EscrowError::InvalidFillDeadline,
        ),
        (
            |o, _| o.open_deadline = o.fill_deadline + 1,
            EscrowError::InvalidFillDeadline,
        ),
    ];
    for (i, (mutate, err)) in cases.into_iter().enumerate() {
        let mut o = env.order(AMOUNT);
        mutate(&mut o, now);
        let r = try_open(&mut env, &o);
        assert_err(r, err);
        let _ = i;
    }
}

#[test]
fn open_accepts_boundaries() {
    let mut env = Env::new();
    let now = env.now();
    let mut o = env.order(1);
    o.min_output_amount = 1;
    o.open_deadline = now;
    o.fill_deadline = now + 7 * 86400;
    try_open(&mut env, &o).expect("boundary order");
}

#[test]
fn open_rejects_mismatched_intent_id() {
    let mut env = Env::new();
    let o = env.order(AMOUNT);
    let mut id = env.id_of(&o);
    id[0] ^= 1;
    let (relayer, user) = (env.relayer.insecure_clone(), env.user.insecure_clone());
    let ix = env.ix_open(&relayer.pubkey(), &o, id, &env.user_token.clone());
    assert_err(
        env.send(&[ix], &[&relayer, &user]),
        EscrowError::IntentIdMismatch,
    );
}

#[test]
fn open_rejects_replay_of_same_order() {
    let mut env = Env::new();
    let o = env.order(AMOUNT);
    env.open(&o);
    assert_fails(try_open(&mut env, &o));
    // even after the intent is terminal, the id stays consumed
    let user = env.user.insecure_clone();
    let ix = env.ix_cancel(&user.pubkey(), &o, &env.user_token.clone());
    env.send(&[ix], &[&user]).unwrap();
    assert_fails(try_open(&mut env, &o));
}

#[test]
fn open_requires_order_user_signature() {
    let mut env = Env::new();
    let mut o = env.order(AMOUNT);
    let mallory = funded(&mut env);
    o.user = mallory.pubkey(); // user field says mallory but funds would come from the real user
    let id = env.id_of(&o);
    let relayer = env.relayer.insecure_clone();
    let ix = env.ix_open(&relayer.pubkey(), &o, id, &env.user_token.clone());
    // mallory signs as `user`, but the token account belongs to the real user
    assert_err(
        env.send(&[ix], &[&relayer, &mallory]),
        anchor(AE::ConstraintTokenOwner),
    );
}

#[test]
fn open_rejects_foreign_token_account() {
    let mut env = Env::new();
    let o = env.order(AMOUNT);
    let id = env.id_of(&o);
    let (relayer, user) = (env.relayer.insecure_clone(), env.user.insecure_clone());
    let ix = env.ix_open(&relayer.pubkey(), &o, id, &env.solver_token.clone());
    assert_err(
        env.send(&[ix], &[&relayer, &user]),
        anchor(AE::ConstraintTokenOwner),
    );
}

#[test]
fn open_rejects_disallowed_or_unknown_mint() {
    let mut env = Env::new();
    let admin = env.admin.insecure_clone();
    let ix = env.ix_set_input_mint(&admin.pubkey(), &env.mint.clone(), false);
    env.send(&[ix], &[&admin]).unwrap();
    let o = env.order(AMOUNT);
    assert_err(try_open(&mut env, &o), EscrowError::TokenNotAllowed);

    // a mint that was never allow-listed has no MintConfig
    let other = env.create_mint();
    let ut = env.create_token_account(&other, &env.user.pubkey());
    env.mint_to(&other, &ut, AMOUNT);
    let mut o = env.order(AMOUNT);
    o.input_mint = other;
    let id = env.id_of(&o);
    let (relayer, user) = (env.relayer.insecure_clone(), env.user.insecure_clone());
    let ix = env.ix_open(&relayer.pubkey(), &o, id, &ut);
    assert_err(
        env.send(&[ix], &[&relayer, &user]),
        anchor(AE::AccountNotInitialized),
    );
}

#[test]
fn open_rejects_unsupported_domain() {
    let mut env = Env::new();
    let admin = env.admin.insecure_clone();
    let ix = env.ix_set_domain(&admin.pubkey(), SUI_TESTNET, false);
    env.send(&[ix], &[&admin]).unwrap();
    let mut o = env.order(AMOUNT);
    o.destination_domain = SUI_TESTNET;
    assert_err(try_open(&mut env, &o), EscrowError::DomainNotSupported);
    let mut o = env.order(AMOUNT);
    o.destination_domain = 9999; // never configured
    assert_err(try_open(&mut env, &o), anchor(AE::AccountNotInitialized));
}

#[test]
fn open_rejects_spoofed_vault() {
    let mut env = Env::new();
    let o = env.order(AMOUNT);
    let id = env.id_of(&o);
    let fake_vault = env.create_token_account(&env.mint.clone(), &env.relayer.pubkey());
    let (relayer, user) = (env.relayer.insecure_clone(), env.user.insecure_clone());
    let mut ix = env.ix_open(&relayer.pubkey(), &o, id, &env.user_token.clone());
    let v = vault_pda(&env.mint);
    for m in ix.accounts.iter_mut().filter(|m| m.pubkey == v) {
        m.pubkey = fake_vault;
    }
    assert_err(
        env.send(&[ix], &[&relayer, &user]),
        anchor(AE::ConstraintSeeds),
    );
}

// ------------------------------------------------------------------ claim

#[test]
fn claim_rejects_wrong_status_deadline_exclusivity_and_unregistered() {
    let mut env = Env::new();
    let solver = env.solver.insecure_clone();
    let o = env.order(AMOUNT);
    let id = env.open_and_claim(&o);
    assert_err(env.claim_as(&solver, &id), EscrowError::InvalidStatus);

    let o = env.order(AMOUNT);
    let id = env.open(&o);
    env.warp_to(o.fill_deadline + 1);
    assert_err(env.claim_as(&solver, &id), EscrowError::FillDeadlinePassed);

    let mut o = env.order(AMOUNT);
    let other = funded(&mut env);
    o.exclusive_solver = other.pubkey();
    let id = env.open(&o);
    assert_err(env.claim_as(&solver, &id), EscrowError::NotExclusiveSolver);

    let o = env.order(AMOUNT);
    let id = env.open(&o);
    let unregistered = funded(&mut env);
    assert_err(
        env.claim_as(&unregistered, &id),
        anchor(AE::AccountNotInitialized),
    );
}

#[test]
fn claim_rejects_solver_without_free_stake() {
    let mut env = Env::new();
    let solver = env.solver.insecure_clone();
    // 2 × MIN_STAKE = 20 bonds; withdraw down to exactly MIN_STAKE, then lock all 10 bonds
    let ix = env.ix_request_withdrawal(&solver.pubkey(), MIN_STAKE);
    env.send(&[ix], &[&solver]).unwrap();
    for _ in 0..(MIN_STAKE / BOND) {
        let o = env.order(1);
        env.open_and_claim(&o);
    }
    let o = env.order(1);
    let id = env.open(&o);
    assert_err(
        env.claim_as(&solver, &id),
        RegistryError::InsufficientFreeStake,
    );
}

#[test]
fn registry_bond_instructions_reject_direct_callers() {
    let mut env = Env::new();
    let solver = env.solver.insecure_clone();
    let id = [7u8; 32];
    let ix = solana_instruction::Instruction {
        program_id: REGISTRY,
        accounts: anchor_lang::ToAccountMetas::to_account_metas(
            &solver_registry::accounts::LockBond {
                escrow_authority: solver.pubkey(),
                solver_authority: solver.pubkey(),
                config: registry_config_pda(),
                solver: solver_pda(&solver.pubkey()),
                bond: bond_pda(&id),
                system_program: solana_sdk_ids::system_program::ID,
            },
            None,
        ),
        data: anchor_lang::InstructionData::data(&solver_registry::instruction::LockBond {
            intent_id: id,
        }),
    };
    assert_err(env.send(&[ix], &[&solver]), RegistryError::OnlyEscrow);

    // release_bond and slash on a real, live bond: only the bound escrow authority may call them
    let o = env.order(AMOUNT);
    let id = env.open_and_claim(&o);
    let release = solana_instruction::Instruction {
        program_id: REGISTRY,
        accounts: anchor_lang::ToAccountMetas::to_account_metas(
            &solver_registry::accounts::ReleaseBond {
                escrow_authority: solver.pubkey(),
                config: registry_config_pda(),
                solver: solver_pda(&solver.pubkey()),
                bond: bond_pda(&id),
                solver_authority: solver.pubkey(),
            },
            None,
        ),
        data: anchor_lang::InstructionData::data(&solver_registry::instruction::ReleaseBond {
            intent_id: id,
        }),
    };
    assert_err(env.send(&[release], &[&solver]), RegistryError::OnlyEscrow);
    let slash = solana_instruction::Instruction {
        program_id: REGISTRY,
        accounts: anchor_lang::ToAccountMetas::to_account_metas(
            &solver_registry::accounts::Slash {
                escrow_authority: solver.pubkey(),
                config: registry_config_pda(),
                solver: solver_pda(&solver.pubkey()),
                bond: bond_pda(&id),
                solver_authority: solver.pubkey(),
                recipient_token: env.solver_stake_token,
                vault: registry_vault_pda(),
                stake_mint: env.stake_mint,
                token_program: TOKEN,
            },
            None,
        ),
        data: anchor_lang::InstructionData::data(&solver_registry::instruction::Slash {
            intent_id: id,
            reason: SlashReason::FailedToFill,
        }),
    };
    assert_err(env.send(&[slash], &[&solver]), RegistryError::OnlyEscrow);
    assert_eq!(
        env.solver_info(&solver.pubkey()).locked,
        BOND,
        "bond untouched"
    );
}

// ------------------------------------------------------------------ settle

fn claimed(env: &mut Env) -> (Order, [u8; 32], Fill) {
    let o = env.order(AMOUNT);
    let id = env.open_and_claim(&o);
    let f = env.fill(&id, &o);
    (o, id, f)
}

#[test]
fn settle_rejects_unclaimed_and_duplicate() {
    let mut env = Env::new();
    let o = env.order(AMOUNT);
    let id = env.open(&o);
    let f = env.fill(&id, &o);
    let s = env.attest(&f, 3);
    // intent.solver is default before a claim, so the payout account check fails first
    assert_fails(env.settle(&o, &f, s));

    let (o, _, f) = claimed(&mut env);
    let s = env.attest(&f, 3);
    env.settle(&o, &f, s.clone()).unwrap();
    assert_err(env.settle(&o, &f, s), EscrowError::InvalidStatus);
}

#[test]
fn settle_rejects_wrong_target() {
    let mut env = Env::new();
    let (o, _, f) = claimed(&mut env);
    let (o2, _, _) = claimed(&mut env);
    // attestation for intent A used to settle intent B
    let s = env.attest(&f, 3);
    assert_err(env.settle(&o2, &f, s), EscrowError::WrongAttestationTarget);
    let mut g = f;
    g.escrow = REGISTRY;
    let s = env.attest(&g, 3);
    assert_err(env.settle(&o, &g, s), EscrowError::WrongAttestationTarget);
    let mut g = f;
    g.solver = env.relayer.pubkey();
    let s = env.attest(&g, 3);
    assert_err(env.settle(&o, &g, s), EscrowError::WrongAttestationTarget);
}

#[test]
fn settle_rejects_each_term_violation() {
    let mut env = Env::new();
    let (o, _, f) = claimed(&mut env);
    type Mutate = fn(&mut Fill, &Order);
    let cases: Vec<Mutate> = vec![
        |f, _| f.destination_domain = SUI_TESTNET,
        |f, _| f.output_token = [9; 32],
        |f, _| f.recipient = [9; 32],
        |f, o| f.output_amount = o.min_output_amount - 1,
        |f, o| f.fill_timestamp = o.fill_deadline as u64 + 1,
    ];
    for m in cases {
        let mut g = f;
        m(&mut g, &o);
        let s = env.attest(&g, 3);
        assert_err(env.settle(&o, &g, s), EscrowError::FillMismatch);
    }
    // boundary: exactly the minimum, exactly at the deadline
    let mut g = f;
    g.fill_timestamp = o.fill_deadline as u64;
    let s = env.attest(&g, 3);
    env.settle(&o, &g, s).expect("boundary fill");
}

#[test]
fn settle_rejects_bad_attestations() {
    let mut env = Env::new();
    let (o, _, f) = claimed(&mut env);
    let good = env.attest(&f, 3);

    // too few (a compromised minority of 2 can't settle)
    assert_err(
        env.settle(&o, &f, good[..2].to_vec()),
        EscrowError::InsufficientSignatures,
    );
    // unsorted
    let mut s = good.clone();
    s.swap(0, 1);
    assert_err(env.settle(&o, &f, s), EscrowError::SignersNotSorted);
    // duplicate signer
    let s = vec![good[0], good[0], good[1]];
    assert_err(env.settle(&o, &f, s), EscrowError::SignersNotSorted);
    // unknown signer (outsider key sorted into place)
    let outsiders = make_attesters(3, 77);
    let s = attest_with(&outsiders, &f, ORIGIN);
    assert_err(env.settle(&o, &f, s), EscrowError::UnknownSigner);
    // invalid v
    let mut s = good.clone();
    s[0][64] = 29;
    assert_err(env.settle(&o, &f, s), EscrowError::InvalidSignature);
    // signed for another origin domain: recovers unrelated addresses
    let s = attest_with(&env.attesters[..3], &f, ORIGIN + 1);
    assert_fails(env.settle(&o, &f, s));
    // still settleable with a good attestation afterwards
    env.settle(&o, &f, good).unwrap();
}

#[test]
fn settle_rejects_high_s() {
    let mut env = Env::new();
    let (o, _, f) = claimed(&mut env);
    let mut s = env.attest(&f, 3);
    s[1] = to_high_s(&s[1]);
    assert_err(env.settle(&o, &f, s), EscrowError::HighS);
}

/// s' = n - s, v' = v ^ 1: the malleated twin of a valid signature.
pub fn to_high_s(sig: &[u8; 65]) -> [u8; 65] {
    const N: [u8; 32] = [
        0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
        0xfe, 0xba, 0xae, 0xdc, 0xe6, 0xaf, 0x48, 0xa0, 0x3b, 0xbf, 0xd2, 0x5e, 0x8c, 0xd0, 0x36,
        0x41, 0x41,
    ];
    let mut out = *sig;
    let mut borrow = 0i16;
    for i in (0..32).rev() {
        let d = N[i] as i16 - sig[32 + i] as i16 - borrow;
        out[32 + i] = d.rem_euclid(256) as u8;
        borrow = if d < 0 { 1 } else { 0 };
    }
    out[64] = 27 + ((sig[64] - 27) ^ 1);
    out
}

#[test]
fn settle_rejects_payout_to_non_solver_account() {
    let mut env = Env::new();
    let (o, _, f) = claimed(&mut env);
    let s = env.attest(&f, 3);
    let caller = env.relayer.insecure_clone();
    let ix = env.ix_settle(&caller.pubkey(), &o, &f, s, &env.user_token.clone());
    assert_err(
        env.send(&[ix], &[&caller]),
        EscrowError::WrongAttestationTarget,
    );
}

// ------------------------------------------------------------------ report / refund / cancel

#[test]
fn report_invalid_fill_rejects_satisfying_fill_and_wrong_status() {
    let mut env = Env::new();
    let (o, id, f) = claimed(&mut env);
    let s = env.attest(&f, 3);
    let caller = env.relayer.insecure_clone();
    let ix = env.ix_report_invalid_fill(&caller.pubkey(), &o, &f, s.clone());
    assert_err(env.send(&[ix], &[&caller]), EscrowError::FillMatchesOrder);
    // below-threshold proof of a bad fill is rejected too
    let mut g = f;
    g.output_amount -= 1;
    let sg = env.attest(&g, 2);
    let ix = env.ix_report_invalid_fill(&caller.pubkey(), &o, &g, sg);
    assert_err(
        env.send(&[ix], &[&caller]),
        EscrowError::InsufficientSignatures,
    );
    env.settle(&o, &f, s).unwrap();
    let sg = env.attest(&g, 3);
    let ix = env.ix_report_invalid_fill(&caller.pubkey(), &o, &g, sg);
    assert_err(env.send(&[ix], &[&caller]), EscrowError::InvalidStatus);
    let _ = id;
}

#[test]
fn refund_timing_and_status() {
    let mut env = Env::new();
    let caller = env.relayer.insecure_clone();
    let o = env.order(AMOUNT);
    env.open(&o);
    env.warp_to(o.fill_deadline);
    let ix = env.ix_refund(&caller.pubkey(), &o, &env.user_token.clone());
    assert_err(
        env.send(&[ix], &[&caller]),
        EscrowError::RefundNotYetAvailable,
    );

    let o = env.order(AMOUNT);
    env.open_and_claim(&o);
    env.warp_to(o.fill_deadline + 1);
    let ix = env.ix_refund(&caller.pubkey(), &o, &env.user_token.clone());
    assert_err(env.send(&[ix], &[&caller]), EscrowError::InvalidStatus);
}

#[test]
fn refund_only_to_user_owned_account() {
    let mut env = Env::new();
    let caller = env.relayer.insecure_clone();
    let o = env.order(AMOUNT);
    env.open(&o);
    env.warp_to(o.fill_deadline + 1);
    let attacker_acct = env.create_token_account(&env.mint.clone(), &caller.pubkey());
    let ix = env.ix_refund(&caller.pubkey(), &o, &attacker_acct);
    assert_err(
        env.send(&[ix], &[&caller]),
        anchor(AE::ConstraintTokenOwner),
    );
}

#[test]
fn refund_claimed_timing_and_status() {
    let mut env = Env::new();
    let caller = env.relayer.insecure_clone();
    let o = env.order(AMOUNT);
    env.open_and_claim(&o);
    env.warp_to(o.fill_deadline + GRACE);
    let ix = env.ix_refund_claimed(&caller.pubkey(), &o);
    assert_err(
        env.send(&[ix], &[&caller]),
        EscrowError::RefundNotYetAvailable,
    );
    env.warp_to(o.fill_deadline + GRACE + 1);
    let ix = env.ix_refund_claimed(&caller.pubkey(), &o);
    env.send(&[ix], &[&caller]).unwrap();
    let ix = env.ix_refund_claimed(&caller.pubkey(), &o);
    assert_fails(env.send(&[ix], &[&caller])); // bond closed / status Refunded
}

#[test]
fn slash_recipient_must_be_user_owned() {
    let mut env = Env::new();
    let caller = env.relayer.insecure_clone();
    let o = env.order(AMOUNT);
    env.open_and_claim(&o);
    env.warp_to(o.fill_deadline + GRACE + 1);
    let theirs = env.create_token_account(&env.stake_mint.clone(), &caller.pubkey());
    let mut ix = env.ix_refund_claimed(&caller.pubkey(), &o);
    let ust = env.user_stake_token;
    for m in ix.accounts.iter_mut().filter(|m| m.pubkey == ust) {
        m.pubkey = theirs;
    }
    assert_err(
        env.send(&[ix], &[&caller]),
        anchor(AE::ConstraintTokenOwner),
    );
}

#[test]
fn cancel_rejects_non_user_and_claimed() {
    let mut env = Env::new();
    let o = env.order(AMOUNT);
    env.open(&o);
    let m = funded(&mut env);
    let ix = env.ix_cancel(&m.pubkey(), &o, &env.user_token.clone());
    assert_err(env.send(&[ix], &[&m]), EscrowError::NotUser);

    let o = env.order(AMOUNT);
    env.open_and_claim(&o);
    let user = env.user.insecure_clone();
    let ix = env.ix_cancel(&user.pubkey(), &o, &env.user_token.clone());
    assert_err(env.send(&[ix], &[&user]), EscrowError::InvalidStatus);
}
