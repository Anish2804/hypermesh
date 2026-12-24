//! Destination fills: exact payout, write-once record, and a solver identity nobody can borrow.
use anchor_lang::error::ErrorCode as AE;
use anchor_lang::{InstructionData, ToAccountMetas};
use hm_solana_tests::*;
use solana_instruction::Instruction;
use solana_keypair::Keypair;
use solana_signer::Signer;

const ID: [u8; 32] = [7; 32];

struct Fixture {
    env: Env,
    /// The solver's origin-chain key.
    evm: Attester,
    recipient: Pubkey,
    recipient_token: Pubkey,
}

impl Fixture {
    fn new() -> Self {
        let mut env = Env::deploy_only(false);
        let mint = env.mint;
        env.mint_to(&mint, &env.solver_token.clone(), 10 * AMOUNT);
        let recipient = Pubkey::new_unique();
        let recipient_token = env.create_token_account(&mint, &recipient);
        Self {
            env,
            evm: Attester::from_seed(99),
            recipient,
            recipient_token,
        }
    }

    fn accounts(&self) -> intent_filler::accounts::FillIntent {
        intent_filler::accounts::FillIntent {
            filler: self.env.solver.pubkey(),
            mint: self.env.mint,
            filler_token: self.env.solver_token,
            recipient: self.recipient,
            recipient_token: self.recipient_token,
            record: fill_record_pda(&ID, &self.evm.addr),
            token_program: TOKEN,
            system_program: solana_sdk_ids::system_program::ID,
        }
    }

    fn auth(&self) -> [u8; 65] {
        self.evm
            .sign(&fill_auth_digest(&ID, &self.env.solver.pubkey()))
    }

    fn send(
        &mut self,
        accounts: intent_filler::accounts::FillIntent,
        solver: [u8; 20],
        amount: u64,
        solver_signature: [u8; 65],
        signer: &Keypair,
    ) -> TxResult {
        let ix = Instruction {
            program_id: FILLER,
            accounts: accounts.to_account_metas(None),
            data: intent_filler::instruction::Fill {
                intent_id: ID,
                solver,
                amount,
                solver_signature,
            }
            .data(),
        };
        self.env.send(&[ix], &[signer])
    }

    /// The valid call with one input changed.
    fn fill_with(&mut self, amount: u64, signature: [u8; 65]) -> TxResult {
        let (accounts, solver) = (self.accounts(), self.evm.addr);
        let signer = self.env.solver.insecure_clone();
        self.send(accounts, solver, amount, signature, &signer)
    }
}

#[test]
fn fill_pays_recipient_and_records_what_happened() {
    let mut f = Fixture::new();
    f.fill_with(AMOUNT, f.auth()).expect("fill");
    assert_eq!(f.env.balance(&f.recipient_token), AMOUNT);
    assert_eq!(f.env.balance(&f.env.solver_token), 9 * AMOUNT);
    let r: FillRecord = f.env.account(&fill_record_pda(&ID, &f.evm.addr));
    assert_eq!((r.intent_id, r.solver), (ID, f.evm.addr));
    assert_eq!(
        (r.filler, r.output_token),
        (f.env.solver.pubkey(), f.env.mint)
    );
    assert_eq!((r.output_amount, r.recipient), (AMOUNT, f.recipient));
    assert_eq!(r.fill_timestamp, f.env.now());
}

#[test]
fn second_fill_by_the_same_solver_fails() {
    let mut f = Fixture::new();
    f.fill_with(AMOUNT, f.auth()).expect("fill");
    assert_fails(f.fill_with(AMOUNT, f.auth()));
    assert_eq!(f.env.balance(&f.recipient_token), AMOUNT);
}

#[test]
fn another_solver_cannot_block_the_claiming_solver() {
    let mut f = Fixture::new();
    let mallory = Attester::from_seed(5);
    let mut accounts = f.accounts();
    accounts.record = fill_record_pda(&ID, &mallory.addr);
    let signature = mallory.sign(&fill_auth_digest(&ID, &f.env.solver.pubkey()));
    let signer = f.env.solver.insecure_clone();
    f.send(accounts, mallory.addr, 1, signature, &signer)
        .expect("own record");
    f.fill_with(AMOUNT, f.auth()).expect("unaffected");
}

#[test]
fn a_fill_cannot_be_recorded_in_another_solvers_name() {
    let mut f = Fixture::new();
    // Signed by a different key.
    let forged = Attester::from_seed(5).sign(&fill_auth_digest(&ID, &f.env.solver.pubkey()));
    assert_err(f.fill_with(1, forged), FillerError::WrongSolver);
    // For another intent.
    let other = f
        .evm
        .sign(&fill_auth_digest(&[8; 32], &f.env.solver.pubkey()));
    assert_err(f.fill_with(1, other), FillerError::WrongSolver);
    // The solver's real signature, replayed by another account.
    let thief = f.env.user.insecure_clone();
    let mut accounts = f.accounts();
    accounts.filler = thief.pubkey();
    accounts.filler_token = f.env.user_token;
    let (solver, auth) = (f.evm.addr, f.auth());
    assert_err(
        f.send(accounts, solver, 1, auth, &thief),
        FillerError::WrongSolver,
    );
    assert!(!f.env.exists(&fill_record_pda(&ID, &f.evm.addr)));
}

#[test]
fn malformed_signatures_are_rejected() {
    let mut f = Fixture::new();
    let mut bad_v = f.auth();
    bad_v[64] = 29;
    assert_err(f.fill_with(1, bad_v), FillerError::InvalidSignature);
    let mut high_s = f.auth();
    high_s[32] = 0xff;
    assert_err(f.fill_with(1, high_s), FillerError::InvalidSignature);
    let mut zero_r = f.auth();
    zero_r[..32].fill(0);
    assert_err(f.fill_with(1, zero_r), FillerError::InvalidSignature);
}

#[test]
fn zero_amount_is_rejected() {
    let mut f = Fixture::new();
    assert_err(f.fill_with(0, f.auth()), FillerError::ZeroAmount);
}

#[test]
fn token_accounts_must_match_mint_and_owner() {
    let mut f = Fixture::new();
    let (solver, auth) = (f.evm.addr, f.auth());
    let signer = f.env.solver.insecure_clone();

    let mut a = f.accounts();
    a.recipient_token = f.env.user_token; // not owned by `recipient`
    assert_err(
        f.send(a, solver, 1, auth, &signer),
        anchor(AE::ConstraintTokenOwner),
    );
    let mut a = f.accounts();
    a.filler_token = f.env.user_token; // not owned by the filler
    assert_err(
        f.send(a, solver, 1, auth, &signer),
        anchor(AE::ConstraintTokenOwner),
    );
    let mut a = f.accounts();
    a.mint = f.env.stake_mint; // claims to deliver a different token
    assert_err(
        f.send(a, solver, 1, auth, &signer),
        anchor(AE::ConstraintTokenMint),
    );
    let mut a = f.accounts();
    a.token_program = ESCROW;
    assert_err(
        f.send(a, solver, 1, auth, &signer),
        anchor(AE::InvalidProgramId),
    );
    let mut a = f.accounts();
    a.record = fill_record_pda(&[8; 32], &f.evm.addr);
    assert_err(
        f.send(a, solver, 1, auth, &signer),
        anchor(AE::ConstraintSeeds),
    );
}

#[test]
fn paying_yourself_from_the_same_account_is_rejected() {
    let mut f = Fixture::new();
    let mut a = f.accounts();
    a.recipient = f.env.solver.pubkey();
    a.recipient_token = f.env.solver_token;
    let (solver, auth) = (f.evm.addr, f.auth());
    let signer = f.env.solver.insecure_clone();
    assert_fails(f.send(a, solver, AMOUNT, auth, &signer));
}
