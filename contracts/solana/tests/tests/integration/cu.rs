//! Compute units per instruction, and the Anchor vs Pinocchio `open` comparison.
//!
//! CU are deterministic for a given program binary and runtime feature set, so these numbers are
//! reproducible on any machine (LiteSVM runs Agave's program runtime). Methodology:
//! docs/BENCHMARKS.md "Solana compute units". `CU_REPORT=path` writes the table as JSON.
use anchor_lang::{AccountDeserialize, InstructionData, ToAccountMetas};
use hm_solana_tests::*;
use solana_signer::Signer;

const PINO: Pubkey = intent_escrow_pinocchio::ID;

fn cu(r: TxResult) -> u64 {
    match r {
        Ok(m) => m.compute_units_consumed,
        Err(f) => panic!("tx failed: {:?}\n{}", f.err, f.meta.logs.join("\n")),
    }
}

/// Mirrors the Anchor escrow's config, mint and domain accounts under the Pinocchio program id
/// (same bytes, PDA bumps re-derived), and creates its vault token account.
fn install_pinocchio(env: &mut Env) {
    env.svm
        .add_program(PINO, &program_bytes("intent_escrow_pinocchio"))
        .unwrap();
    let mirror =
        |env: &mut Env, from: Pubkey, seeds: &[&[u8]], bump_offsets: &[(usize, &[&[u8]])]| {
            let mut a = env.svm.get_account(&from).unwrap();
            a.owner = PINO;
            let (to, _) = Pubkey::find_program_address(seeds, &PINO);
            for (off, s) in bump_offsets {
                a.data[*off] = Pubkey::find_program_address(s, &PINO).1;
            }
            env.svm.set_account(to, a).unwrap();
        };
    let mint = env.mint;
    // EscrowConfig: bump at 757, authority_bump at 758
    mirror(
        env,
        config_pda(),
        &[b"config"],
        &[(757, &[b"config"]), (758, &[b"authority"])],
    );
    mirror(
        env,
        mint_config_pda(&mint),
        &[b"mint", mint.as_ref()],
        &[
            (49, &[b"mint", mint.as_ref()]),
            (50, &[b"vault", mint.as_ref()]),
        ],
    );
    mirror(
        env,
        domain_pda(SUI_LOCALNET),
        &[b"domain", &SUI_LOCALNET.to_le_bytes()],
        &[(17, &[b"domain", &SUI_LOCALNET.to_le_bytes()])],
    );
    // vault: an initialized, empty token account at the Pinocchio vault PDA
    let mut v = env.svm.get_account(&vault_pda(&mint)).unwrap();
    v.data[64..72].copy_from_slice(&0u64.to_le_bytes());
    let pv = Pubkey::find_program_address(&[b"vault", mint.as_ref()], &PINO).0;
    env.svm.set_account(pv, v).unwrap();
}

fn pino_open_ix(env: &Env, order: &Order, id: [u8; 32]) -> solana_instruction::Instruction {
    let p = |s: &[&[u8]]| Pubkey::find_program_address(s, &PINO).0;
    solana_instruction::Instruction {
        program_id: PINO,
        accounts: intent_escrow::accounts::Open {
            payer: env.relayer.pubkey(),
            user: order.user,
            config: p(&[b"config"]),
            mint_config: p(&[b"mint", order.input_mint.as_ref()]),
            domain_config: p(&[b"domain", &order.destination_domain.to_le_bytes()]),
            intent: p(&[b"intent", &id]),
            user_token: env.user_token,
            vault: p(&[b"vault", order.input_mint.as_ref()]),
            mint: order.input_mint,
            token_program: TOKEN,
            system_program: solana_sdk_ids::system_program::ID,
        }
        .to_account_metas(None),
        data: intent_escrow::instruction::Open {
            order: *order,
            intent_id: id,
        }
        .data(),
    }
}

fn send_pino(env: &mut Env, order: &Order, id: [u8; 32]) -> TxResult {
    let ix = pino_open_ix(env, order, id);
    let (r, u) = (env.relayer.insecure_clone(), env.user.insecure_clone());
    env.send(&[ix], &[&r, &u])
}

#[test]
fn pinocchio_discriminators_match_anchor() {
    use anchor_lang::Discriminator;
    assert_eq!(
        intent_escrow_pinocchio::DISC_CONFIG,
        EscrowConfig::DISCRIMINATOR
    );
    assert_eq!(
        intent_escrow_pinocchio::DISC_MINT_CONFIG,
        MintConfig::DISCRIMINATOR
    );
    assert_eq!(
        intent_escrow_pinocchio::DISC_DOMAIN_CONFIG,
        DomainConfig::DISCRIMINATOR
    );
    assert_eq!(intent_escrow_pinocchio::DISC_INTENT, Intent::DISCRIMINATOR);
    assert_eq!(
        intent_escrow_pinocchio::DISC_IX_OPEN,
        intent_escrow::instruction::Open::DISCRIMINATOR
    );
    assert_eq!(
        intent_escrow_pinocchio::DISC_EVENT_OPENED,
        intent_escrow::events::IntentOpened::DISCRIMINATOR
    );
    assert_eq!(
        intent_escrow_pinocchio::INTENT_LEN,
        8 + <Intent as anchor_lang::Space>::INIT_SPACE
    );
}

#[test]
fn pinocchio_open_matches_anchor_behaviour() {
    let mut env = Env::new();
    install_pinocchio(&mut env);
    let o = env.order(AMOUNT);
    let id = crypto::intent_id(&PINO, ORIGIN, &o);
    let before = env.balance(&env.user_token);
    let r = send_pino(&mut env, &o, id).expect("pinocchio open");
    assert_eq!(env.balance(&env.user_token), before - AMOUNT);
    let pi = Pubkey::find_program_address(&[b"intent", &id], &PINO).0;
    let a = env.svm.get_account(&pi).unwrap();
    let it = Intent::try_deserialize(&mut a.data.as_slice())
        .expect("Anchor can decode the Pinocchio intent");
    assert_eq!(
        (it.intent_id, it.order, it.status, it.solver),
        (id, o, IntentStatus::Open, Pubkey::default())
    );
    let mc = Pubkey::find_program_address(&[b"mint", env.mint.as_ref()], &PINO).0;
    let m: MintConfig = env.account(&mc);
    assert_eq!(m.escrowed, AMOUNT);
    assert!(
        r.logs.iter().any(|l| l.starts_with("Program data: ")),
        "event emitted"
    );
    // replay rejected, mismatched id rejected with the Anchor error code
    assert_fails(send_pino(&mut env, &o, id));
    let o2 = env.order(AMOUNT);
    assert_err(
        send_pino(&mut env, &o2, [1; 32]),
        EscrowError::IntentIdMismatch,
    );
    // order validation parity
    let mut o3 = env.order(AMOUNT);
    o3.min_output_amount = 0;
    assert_err(
        send_pino(&mut env, &o3, crypto::intent_id(&PINO, ORIGIN, &o3)),
        EscrowError::ZeroAmount,
    );
    let mut o4 = env.order(AMOUNT);
    o4.open_deadline = env.now() - 1;
    assert_err(
        send_pino(&mut env, &o4, crypto::intent_id(&PINO, ORIGIN, &o4)),
        EscrowError::OpenDeadlinePassed,
    );
    let mut o5 = env.order(AMOUNT);
    o5.user = env.relayer.pubkey(); // relayer signs as `user`, but the token account is the real user's
    let ix = pino_open_ix(&env, &o5, crypto::intent_id(&PINO, ORIGIN, &o5));
    let r = env.relayer.insecure_clone();
    assert_fails(env.send(&[ix], &[&r]));
}

#[test]
fn compute_unit_table() {
    let mut rows: Vec<(String, u64)> = vec![];
    let mut env = Env::new();
    install_pinocchio(&mut env);

    // open: Anchor vs Pinocchio. Both create the intent PDA with its canonical bump, and the bump
    // search cost depends on the (random-key-derived) intent id, so one sample is not representative:
    // measure OPEN_SAMPLES orders each and report min / median / max.
    const OPEN_SAMPLES: usize = 64;
    let (relayer, user) = (env.relayer.insecure_clone(), env.user.insecure_clone());
    let (mut a_cu, mut p_cu) = (vec![], vec![]);
    let mut first = None;
    for _ in 0..OPEN_SAMPLES {
        let o = env.order(1_000);
        let id = env.id_of(&o);
        let ix = env.ix_open(&relayer.pubkey(), &o, id, &env.user_token.clone());
        a_cu.push(cu(env.send(&[ix], &[&relayer, &user])));
        first.get_or_insert((o, id));
        let po = env.order(1_000);
        let pid = crypto::intent_id(&PINO, ORIGIN, &po);
        p_cu.push(cu(send_pino(&mut env, &po, pid)));
    }
    a_cu.sort_unstable();
    p_cu.sort_unstable();
    let med = |v: &Vec<u64>| v[v.len() / 2];
    // min = cost when the first bump tried is valid (deterministic; each extra bump iteration adds
    // ~1,500 CU in both programs). This is the like-for-like comparison.
    rows.push(("open (Anchor), no extra bump search".into(), a_cu[0]));
    rows.push(("open (Pinocchio), no extra bump search".into(), p_cu[0]));
    println!(
        "open CU over {OPEN_SAMPLES} orders each: Anchor min/median/max {}/{}/{}, Pinocchio {}/{}/{}",
        a_cu[0], med(&a_cu), a_cu[OPEN_SAMPLES - 1], p_cu[0], med(&p_cu), p_cu[OPEN_SAMPLES - 1]
    );
    let (o, id) = first.unwrap();

    let solver = env.solver.insecure_clone();
    rows.push((
        "claim (locks bond via CPI)".into(),
        cu(env.claim_as(&solver, &id)),
    ));
    let f = env.fill(&id, &o);
    let s = env.attest(&f, 3);
    rows.push((
        "settle (3-of-5 secp256k1)".into(),
        cu(env.settle(&o, &f, s)),
    ));

    let o = env.order(AMOUNT);
    let id = env.open_and_claim(&o);
    let f = env.fill(&id, &o);
    let s = env.attest(&f, 5);
    rows.push((
        "settle (5-of-5 secp256k1)".into(),
        cu(env.settle(&o, &f, s)),
    ));

    let o = env.order(AMOUNT);
    let id = env.open_and_claim(&o);
    let mut f = env.fill(&id, &o);
    f.output_amount -= 1;
    let s = env.attest(&f, 3);
    let ix = env.ix_report_invalid_fill(&relayer.pubkey(), &o, &f, s);
    rows.push((
        "report_invalid_fill (3-of-5, slash)".into(),
        cu(env.send(&[ix], &[&relayer])),
    ));

    let o = env.order(AMOUNT);
    env.open(&o);
    let ix = env.ix_cancel(&user.pubkey(), &o, &env.user_token.clone());
    rows.push(("cancel".into(), cu(env.send(&[ix], &[&user]))));

    let o1 = env.order(AMOUNT);
    env.open(&o1);
    let o2 = env.order(AMOUNT);
    env.open_and_claim(&o2);
    env.warp_to(o2.fill_deadline + GRACE + 1);
    let ix = env.ix_refund(&relayer.pubkey(), &o1, &env.user_token.clone());
    rows.push((
        "refund (unclaimed)".into(),
        cu(env.send(&[ix], &[&relayer])),
    ));
    let ix = env.ix_refund_claimed(&relayer.pubkey(), &o2);
    rows.push((
        "refund_claimed (slash)".into(),
        cu(env.send(&[ix], &[&relayer])),
    ));

    println!("\n| Instruction | CU |\n|---|---|");
    for (n, c) in &rows {
        println!("| {n} | {c} |");
    }
    let anchor_open = rows[0].1 as f64;
    let pino_open = rows[1].1 as f64;
    println!(
        "Pinocchio open uses {:.1}% of Anchor open CU",
        100.0 * pino_open / anchor_open
    );
    assert!(rows[1].1 < rows[0].1, "Pinocchio open should be cheaper");
    for (n, c) in &rows {
        assert!(*c < 1_400_000, "{n} exceeds the per-tx CU cap");
    }
    if let Ok(path) = std::env::var("CU_REPORT") {
        let json: Vec<String> = rows
            .iter()
            .map(|(n, c)| format!("  {{\"instruction\": \"{n}\", \"cu\": {c}}}"))
            .collect();
        std::fs::write(path, format!("[\n{}\n]\n", json.join(",\n"))).unwrap();
    }
}
