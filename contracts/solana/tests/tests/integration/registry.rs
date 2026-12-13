//! Solver registry: stake lifecycle, bonds, and admin binding.
use anchor_lang::error::ErrorCode as AE;
use hm_solana_tests::*;
use solana_keypair::Keypair;
use solana_signer::Signer;

fn new_solver(env: &mut Env, stake_balance: u64) -> (Keypair, Pubkey) {
    let k = Keypair::new();
    env.svm.airdrop(&k.pubkey(), 10_000_000_000).unwrap();
    let t = env.create_token_account(&env.stake_mint.clone(), &k.pubkey());
    env.mint_to(&env.stake_mint.clone(), &t, stake_balance);
    (k, t)
}

#[test]
fn initialize_validates_config() {
    let mut env = Env::deploy_only(false);
    let admin = env.admin.insecure_clone();
    for (min, bond, cd) in [
        (MIN_STAKE, 0, COOLDOWN),
        (BOND - 1, BOND, COOLDOWN),
        (MIN_STAKE, BOND, -1),
        (MIN_STAKE, BOND, 30 * 86400 + 1),
    ] {
        let ix = env.ix_registry_initialize(&admin.pubkey(), min, bond, cd);
        assert_err(env.send(&[ix], &[&admin]), RegistryError::InvalidConfig);
    }
}

#[test]
fn bind_escrow_is_admin_only_once_and_nonzero() {
    let mut env = Env::deploy_only(false);
    let admin = env.admin.insecure_clone();
    let ix = env.ix_registry_initialize(&admin.pubkey(), MIN_STAKE, BOND, COOLDOWN);
    env.send(&[ix], &[&admin]).unwrap();
    let m = Keypair::new();
    env.svm.airdrop(&m.pubkey(), 1_000_000_000).unwrap();
    let ix = env.ix_bind_escrow(&m.pubkey(), authority_pda());
    assert_err(env.send(&[ix], &[&m]), RegistryError::NotAdmin);
    let ix = env.ix_bind_escrow(&admin.pubkey(), Pubkey::default());
    assert_err(env.send(&[ix], &[&admin]), RegistryError::ZeroAddress);
    let ix = env.ix_bind_escrow(&admin.pubkey(), authority_pda());
    env.send(&[ix], &[&admin]).unwrap();
    let ix = env.ix_bind_escrow(&admin.pubkey(), m.pubkey());
    assert_err(
        env.send(&[ix], &[&admin]),
        RegistryError::EscrowAlreadyBound,
    );
}

#[test]
fn register_rules() {
    let mut env = Env::new();
    let (s, t) = new_solver(&mut env, 3 * MIN_STAKE);
    let ix = env.ix_register(&s.pubkey(), &t, MIN_STAKE - 1);
    assert_err(env.send(&[ix], &[&s]), RegistryError::StakeBelowMinimum);
    let ix = env.ix_register(&s.pubkey(), &env.solver_stake_token.clone(), MIN_STAKE);
    assert_err(env.send(&[ix], &[&s]), anchor(AE::ConstraintTokenOwner));
    let wrong_mint = env.create_token_account(&env.mint.clone(), &s.pubkey());
    let ix = env.ix_register(&s.pubkey(), &wrong_mint, MIN_STAKE);
    assert_err(env.send(&[ix], &[&s]), anchor(AE::ConstraintTokenMint));
    let ix = env.ix_register(&s.pubkey(), &t, MIN_STAKE);
    env.send(&[ix], &[&s]).unwrap();
    assert_eq!(env.solver_info(&s.pubkey()).stake, MIN_STAKE);
    assert_eq!(env.balance(&registry_vault_pda()), 3 * MIN_STAKE);
    let ix = env.ix_register(&s.pubkey(), &t, MIN_STAKE);
    assert_fails(env.send(&[ix], &[&s]));
}

#[test]
fn add_stake_rules() {
    let mut env = Env::new();
    let solver = env.solver.insecure_clone();
    let st = env.solver_stake_token;
    let ix = env.ix_add_stake(&solver.pubkey(), &st, 0);
    assert_err(env.send(&[ix], &[&solver]), RegistryError::ZeroAmount);
    let ix = env.ix_add_stake(&solver.pubkey(), &st, 5);
    env.send(&[ix], &[&solver]).unwrap();
    assert_eq!(env.solver_info(&solver.pubkey()).stake, 2 * MIN_STAKE + 5);
    let (s2, t2) = new_solver(&mut env, MIN_STAKE);
    let ix = env.ix_add_stake(&s2.pubkey(), &t2, 5);
    assert_err(env.send(&[ix], &[&s2]), anchor(AE::AccountNotInitialized));
}

#[test]
fn withdrawal_lifecycle_and_cooldown() {
    let mut env = Env::new();
    let solver = env.solver.insecure_clone();
    let st = env.solver_stake_token;
    let ix = env.ix_withdraw(&solver.pubkey(), &st);
    assert_err(
        env.send(&[ix], &[&solver]),
        RegistryError::NothingToWithdraw,
    );
    let ix = env.ix_request_withdrawal(&solver.pubkey(), 0);
    assert_err(env.send(&[ix], &[&solver]), RegistryError::ZeroAmount);
    let ix = env.ix_request_withdrawal(&solver.pubkey(), 2 * MIN_STAKE + 1);
    assert_err(
        env.send(&[ix], &[&solver]),
        RegistryError::InsufficientFreeStake,
    );

    let before = env.balance(&st);
    let ix = env.ix_request_withdrawal(&solver.pubkey(), MIN_STAKE);
    env.send(&[ix], &[&solver]).unwrap();
    let s = env.solver_info(&solver.pubkey());
    assert_eq!(
        (s.stake, s.pending_withdrawal, s.withdrawable_at),
        (MIN_STAKE, MIN_STAKE, T0 + COOLDOWN)
    );
    env.warp_to(T0 + COOLDOWN - 1);
    let ix = env.ix_withdraw(&solver.pubkey(), &st);
    assert_err(
        env.send(&[ix], &[&solver]),
        RegistryError::WithdrawalNotReady,
    );
    env.warp_to(T0 + COOLDOWN);
    // withdrawal must go to the solver's own account
    let ix = env.ix_withdraw(&solver.pubkey(), &env.user_stake_token.clone());
    assert_err(
        env.send(&[ix], &[&solver]),
        anchor(AE::ConstraintTokenOwner),
    );
    let ix = env.ix_withdraw(&solver.pubkey(), &st);
    env.send(&[ix], &[&solver]).unwrap();
    assert_eq!(env.balance(&st), before + MIN_STAKE);
    assert_eq!(env.solver_info(&solver.pubkey()).pending_withdrawal, 0);
}

#[test]
fn withdrawal_cannot_touch_locked_bond() {
    let mut env = Env::new();
    let solver = env.solver.insecure_clone();
    let o = env.order(AMOUNT);
    env.open_and_claim(&o);
    let ix = env.ix_request_withdrawal(&solver.pubkey(), 2 * MIN_STAKE - BOND + 1);
    assert_err(
        env.send(&[ix], &[&solver]),
        RegistryError::InsufficientFreeStake,
    );
    let ix = env.ix_request_withdrawal(&solver.pubkey(), 2 * MIN_STAKE - BOND);
    env.send(&[ix], &[&solver]).unwrap();
    let s = env.solver_info(&solver.pubkey());
    assert_eq!((s.stake, s.locked), (BOND, BOND));
    // the remaining stake is below the minimum: no new claims
    let o2 = env.order(AMOUNT);
    let id2 = env.open(&o2);
    assert_err(
        env.claim_as(&solver, &id2),
        RegistryError::StakeBelowMinimum,
    );
    // ... but the locked bond is still slashable
    env.warp_to(o.fill_deadline + GRACE + 1);
    let caller = env.relayer.insecure_clone();
    let ix = env.ix_refund_claimed(&caller.pubkey(), &o);
    env.send(&[ix], &[&caller]).unwrap();
    let s = env.solver_info(&solver.pubkey());
    assert_eq!(
        (s.stake, s.locked, s.pending_withdrawal),
        (0, 0, 2 * MIN_STAKE - BOND)
    );
}
