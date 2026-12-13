//! Timelocked committee rotation.
use hm_solana_tests::*;
use solana_keypair::Keypair;
use solana_signer::Signer;

fn propose(env: &mut Env, signers: Vec<[u8; 20]>, threshold: u8) -> TxResult {
    let admin = env.admin.insecure_clone();
    let ix = env.ix_admin(
        &admin.pubkey(),
        intent_escrow::instruction::ProposeCommittee { signers, threshold },
    );
    env.send(&[ix], &[&admin])
}

fn execute(env: &mut Env) -> TxResult {
    let k = env.relayer.insecure_clone();
    let ix = env.ix_execute_committee();
    env.send(&[ix], &[&k])
}

#[test]
fn rotation_flow_and_old_committee_rejected() {
    let mut env = Env::new();
    let o = env.order(AMOUNT);
    let id = env.open_and_claim(&o);
    let new = make_attesters(3, 5);
    let addrs: Vec<[u8; 20]> = new.iter().map(|a| a.addr).collect();
    propose(&mut env, addrs.clone(), 2).unwrap();
    let cfg = env.escrow_config();
    assert_eq!(cfg.pending_eta, T0 + ROTATION_DELAY);
    assert_eq!(cfg.epoch, 1);
    assert_err(
        propose(&mut env, addrs.clone(), 2),
        EscrowError::PendingCommitteeExists,
    );
    env.warp_to(T0 + ROTATION_DELAY - 1);
    assert_err(execute(&mut env), EscrowError::TimelockNotElapsed);
    env.warp_to(T0 + ROTATION_DELAY);
    execute(&mut env).unwrap();
    let cfg = env.escrow_config();
    assert_eq!(
        (cfg.epoch, cfg.threshold, cfg.committee_len, cfg.pending_eta),
        (2, 2, 3, 0)
    );
    assert_eq!(cfg.committee(), addrs.as_slice());

    // a fill observed before the rotation: the old committee can no longer attest it
    let f = env.fill(&id, &o);
    let mut f = f;
    f.fill_timestamp = o.fill_deadline as u64;
    let old = env.attest(&f, 3);
    assert_fails(env.settle(&o, &f, old)); // UnknownSigner or SignersNotSorted
    let s = attest_with(&new[..2], &f, ORIGIN);
    env.settle(&o, &f, s).expect("new committee settles");
}

#[test]
fn cancel_and_execute_require_pending() {
    let mut env = Env::new();
    assert_err(execute(&mut env), EscrowError::NoPendingCommittee);
    let admin = env.admin.insecure_clone();
    let ix = env.ix_admin(
        &admin.pubkey(),
        intent_escrow::instruction::CancelCommittee {},
    );
    assert_err(
        env.send(std::slice::from_ref(&ix), &[&admin]),
        EscrowError::NoPendingCommittee,
    );
    let addrs: Vec<[u8; 20]> = make_attesters(3, 6).iter().map(|a| a.addr).collect();
    propose(&mut env, addrs, 2).unwrap();
    env.send(&[ix], &[&admin]).unwrap();
    env.warp_to(T0 + ROTATION_DELAY);
    assert_err(execute(&mut env), EscrowError::NoPendingCommittee);
}

#[test]
fn proposal_is_validated_and_admin_only() {
    let mut env = Env::new();
    let addrs: Vec<[u8; 20]> = make_attesters(4, 7).iter().map(|a| a.addr).collect();
    assert_err(
        propose(&mut env, addrs.clone(), 2),
        EscrowError::InvalidCommittee,
    ); // 2 of 4 not a majority
    assert_err(propose(&mut env, vec![], 0), EscrowError::InvalidCommittee);
    let m = Keypair::new();
    env.svm.airdrop(&m.pubkey(), 1_000_000_000).unwrap();
    let ix = env.ix_admin(
        &m.pubkey(),
        intent_escrow::instruction::ProposeCommittee {
            signers: addrs,
            threshold: 3,
        },
    );
    assert_err(env.send(&[ix], &[&m]), EscrowError::NotAdmin);
}

#[test]
fn max_committee_of_sixteen() {
    let mut env = Env::new();
    let big = make_attesters(16, 8);
    propose(&mut env, big.iter().map(|a| a.addr).collect(), 9).expect("16 signers, threshold 9");
}
