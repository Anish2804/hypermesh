//! Happy paths and fund accounting (mirrors contracts/evm/test/unit/IntentEscrow.t.sol).
use hm_solana_tests::*;
use solana_signer::Signer;

#[test]
fn open_escrows_funds_and_records_order() {
    let mut env = Env::new();
    let o = env.order(AMOUNT);
    let before = env.balance(&env.user_token);
    let id = env.open(&o);
    assert_eq!(env.balance(&env.user_token), before - AMOUNT);
    assert_eq!(env.balance(&vault_pda(&env.mint)), AMOUNT);
    assert_eq!(env.mint_config().escrowed, AMOUNT);
    let it = env.intent(&id);
    assert_eq!(it.status, IntentStatus::Open);
    assert_eq!(it.order, o);
    assert_eq!(it.intent_id, crypto::intent_id(&ESCROW, ORIGIN, &o));
}

#[test]
fn intent_id_binds_program_domain_and_every_field() {
    let env = Env::new();
    let o = env.order_with_nonce(AMOUNT, 7);
    let base = crypto::intent_id(&ESCROW, ORIGIN, &o);
    assert_ne!(
        base,
        crypto::intent_id(&ESCROW, ORIGIN + 1, &o),
        "origin domain"
    );
    assert_ne!(
        base,
        crypto::intent_id(&REGISTRY, ORIGIN, &o),
        "escrow program"
    );
    let mut o2 = o;
    o2.nonce += 1;
    assert_ne!(base, crypto::intent_id(&ESCROW, ORIGIN, &o2), "nonce");
    let mut o3 = o;
    o3.min_output_amount -= 1;
    assert_ne!(base, crypto::intent_id(&ESCROW, ORIGIN, &o3), "terms");
}

#[test]
fn claim_locks_bond() {
    let mut env = Env::new();
    let o = env.order(AMOUNT);
    let id = env.open_and_claim(&o);
    let it = env.intent(&id);
    assert_eq!(it.status, IntentStatus::Claimed);
    assert_eq!(it.solver, env.solver.pubkey());
    assert_eq!(env.solver_info(&env.solver.pubkey()).locked, BOND);
    assert!(env.exists(&bond_pda(&id)));
}

#[test]
fn settle_pays_solver_and_releases_bond() {
    let mut env = Env::new();
    let o = env.order(AMOUNT);
    let id = env.open_and_claim(&o);
    let f = env.fill(&id, &o);
    let sigs = env.attest(&f, THRESHOLD as usize);
    let before = env.balance(&env.solver_token);
    env.settle(&o, &f, sigs).expect("settle");
    assert_eq!(env.balance(&env.solver_token), before + AMOUNT);
    assert_eq!(env.balance(&vault_pda(&env.mint)), 0);
    assert_eq!(env.mint_config().escrowed, 0);
    assert_eq!(env.intent(&id).status, IntentStatus::Settled);
    let s = env.solver_info(&env.solver.pubkey());
    assert_eq!(
        (s.locked, s.successful_fills, s.stake),
        (0, 1, 2 * MIN_STAKE)
    );
    assert!(!env.exists(&bond_pda(&id)), "bond account closed");
}

#[test]
fn settle_accepts_all_five_signatures_and_overfill() {
    let mut env = Env::new();
    let o = env.order(AMOUNT);
    let id = env.open_and_claim(&o);
    let mut f = env.fill(&id, &o);
    f.output_amount = o.min_output_amount + 1;
    let sigs = env.attest(&f, N_ATTESTERS);
    env.settle(&o, &f, sigs).expect("settle 5-of-5");
}

#[test]
fn settle_accepts_any_threshold_subset_in_order() {
    let mut env = Env::new();
    let o = env.order(AMOUNT);
    let id = env.open_and_claim(&o);
    let f = env.fill(&id, &o);
    let picked = [&env.attesters[0], &env.attesters[2], &env.attesters[4]];
    let d = crypto::fill_digest(ORIGIN, &f);
    let sigs: Vec<[u8; 65]> = picked.iter().map(|a| a.sign(&d)).collect();
    env.settle(&o, &f, sigs).expect("non-contiguous subset");
}

#[test]
fn settle_accepts_v_as_zero_or_one() {
    let mut env = Env::new();
    let o = env.order(AMOUNT);
    let id = env.open_and_claim(&o);
    let f = env.fill(&id, &o);
    let mut sigs = env.attest(&f, THRESHOLD as usize);
    for s in sigs.iter_mut() {
        s[64] -= 27;
    }
    env.settle(&o, &f, sigs).expect("v in {0,1}");
}

#[test]
fn cancel_returns_funds_before_claim() {
    let mut env = Env::new();
    let o = env.order(AMOUNT);
    let before = env.balance(&env.user_token);
    let id = env.open(&o);
    let user = env.user.insecure_clone();
    let ix = env.ix_cancel(&user.pubkey(), &o, &env.user_token.clone());
    env.send(&[ix], &[&user]).expect("cancel");
    assert_eq!(env.balance(&env.user_token), before);
    assert_eq!(env.intent(&id).status, IntentStatus::Cancelled);
    assert_eq!(env.mint_config().escrowed, 0);
}

#[test]
fn refund_unclaimed_after_deadline_is_permissionless() {
    let mut env = Env::new();
    let o = env.order(AMOUNT);
    let before = env.balance(&env.user_token);
    let id = env.open(&o);
    env.warp_to(o.fill_deadline + 1);
    let stranger = solana_keypair::Keypair::new();
    env.svm.airdrop(&stranger.pubkey(), 1_000_000_000).unwrap();
    let ix = env.ix_refund(&stranger.pubkey(), &o, &env.user_token.clone());
    env.send(&[ix], &[&stranger]).expect("refund");
    assert_eq!(env.balance(&env.user_token), before);
    assert_eq!(env.intent(&id).status, IntentStatus::Refunded);
}

#[test]
fn refund_claimed_after_grace_refunds_and_slashes_to_user() {
    let mut env = Env::new();
    let o = env.order(AMOUNT);
    let (u0, us0) = (
        env.balance(&env.user_token),
        env.balance(&env.user_stake_token),
    );
    let id = env.open_and_claim(&o);
    env.warp_to(o.fill_deadline + GRACE + 1);
    let caller = env.relayer.insecure_clone();
    let ix = env.ix_refund_claimed(&caller.pubkey(), &o);
    env.send(&[ix], &[&caller]).expect("refund_claimed");
    assert_eq!(env.balance(&env.user_token), u0);
    assert_eq!(env.balance(&env.user_stake_token), us0 + BOND);
    let s = env.solver_info(&env.solver.pubkey());
    assert_eq!((s.stake, s.locked, s.slashes), (2 * MIN_STAKE - BOND, 0, 1));
    assert_eq!(env.intent(&id).status, IntentStatus::Refunded);
    assert!(!env.exists(&bond_pda(&id)));
}

#[test]
fn report_invalid_fill_refunds_and_slashes() {
    let mut env = Env::new();
    let o = env.order(AMOUNT);
    let (u0, us0) = (
        env.balance(&env.user_token),
        env.balance(&env.user_stake_token),
    );
    let id = env.open_and_claim(&o);
    let mut f = env.fill(&id, &o);
    f.output_amount = o.min_output_amount - 1; // under-filled
    let sigs = env.attest(&f, THRESHOLD as usize);
    let caller = env.relayer.insecure_clone();
    let ix = env.ix_report_invalid_fill(&caller.pubkey(), &o, &f, sigs);
    env.send(&[ix], &[&caller]).expect("report");
    assert_eq!(env.balance(&env.user_token), u0);
    assert_eq!(env.balance(&env.user_stake_token), us0 + BOND);
    assert_eq!(env.intent(&id).status, IntentStatus::Refunded);
    assert_eq!(env.solver_info(&env.solver.pubkey()).slashes, 1);
}

#[test]
fn same_stake_and_input_mint_slash_path_works() {
    let mut env = Env::with_options(true);
    assert_eq!(env.user_token, env.user_stake_token);
    let o = env.order(AMOUNT);
    let u0 = env.balance(&env.user_token);
    env.open_and_claim(&o);
    env.warp_to(o.fill_deadline + GRACE + 1);
    let caller = env.relayer.insecure_clone();
    let ix = env.ix_refund_claimed(&caller.pubkey(), &o);
    env.send(&[ix], &[&caller])
        .expect("refund_claimed with dup account");
    assert_eq!(env.balance(&env.user_token), u0 + BOND);
}

#[test]
fn pause_blocks_open_and_claim_but_not_exits() {
    let mut env = Env::new();
    let o1 = env.order(AMOUNT);
    let o2 = env.order(AMOUNT);
    let o3 = env.order(AMOUNT);
    let id1 = env.open_and_claim(&o1);
    env.open(&o2);
    let id3 = env.open(&o3);
    let admin = env.admin.insecure_clone();
    let ix = env.ix_admin(
        &admin.pubkey(),
        intent_escrow::instruction::SetPaused { paused: true },
    );
    env.send(&[ix], &[&admin]).unwrap();

    // open and claim are blocked
    let o4 = env.order(AMOUNT);
    let (relayer, user) = (env.relayer.insecure_clone(), env.user.insecure_clone());
    let ix = env.ix_open(
        &relayer.pubkey(),
        &o4,
        env.id_of(&o4),
        &env.user_token.clone(),
    );
    assert_err(env.send(&[ix], &[&relayer, &user]), EscrowError::Paused);
    let solver = env.solver.insecure_clone();
    assert_err(env.claim_as(&solver, &id3), EscrowError::Paused);

    // exits work: settle, cancel, refund
    let f = env.fill(&id1, &o1);
    let sigs = env.attest(&f, THRESHOLD as usize);
    env.settle(&o1, &f, sigs).expect("settle while paused");
    let ix = env.ix_cancel(&user.pubkey(), &o2, &env.user_token.clone());
    env.send(&[ix], &[&user]).expect("cancel while paused");
    env.warp_to(o3.fill_deadline + 1);
    let ix = env.ix_refund(&relayer.pubkey(), &o3, &env.user_token.clone());
    env.send(&[ix], &[&relayer]).expect("refund while paused");
}

#[test]
fn exclusive_solver_can_claim() {
    let mut env = Env::new();
    let mut o = env.order(AMOUNT);
    o.exclusive_solver = env.solver.pubkey();
    env.open_and_claim(&o);
}

#[test]
fn conservation_across_many_lifecycles() {
    let mut env = Env::new();
    let supply_in = env.total_supply(&env.mint);
    let supply_stake = env.total_supply(&env.stake_mint);
    let mut open_sum = 0u64;
    for i in 0..6u64 {
        let o = env.order(AMOUNT + i);
        match i % 3 {
            0 => {
                let id = env.open_and_claim(&o);
                let f = env.fill(&id, &o);
                let s = env.attest(&f, THRESHOLD as usize);
                env.settle(&o, &f, s).unwrap();
            }
            1 => {
                env.open(&o);
                open_sum += o.input_amount;
            }
            _ => {
                env.open_and_claim(&o);
                open_sum += o.input_amount;
            }
        }
    }
    assert_eq!(env.balance(&vault_pda(&env.mint)), open_sum);
    assert_eq!(env.mint_config().escrowed, open_sum);
    assert_eq!(env.total_supply(&env.mint), supply_in);
    assert_eq!(env.total_supply(&env.stake_mint), supply_stake);
    assert_eq!(env.solver_info(&env.solver.pubkey()).locked, 2 * BOND);
}
