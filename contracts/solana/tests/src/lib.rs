//! LiteSVM harness for the HyperMesh Solana programs.
//!
//! Loads the SBF binaries built by `anchor build` (target/deploy/*.so), deploys them with the
//! upgradeable loader (upgrade authority = admin, so the gated `initialize` can run), and builds
//! the same fixture as the EVM `BaseTest`: two mints, a 3-of-5 secp256k1 committee, a registered
//! solver, and a funded user. Constants mirror contracts/evm/test/utils/BaseTest.sol.
#![allow(clippy::too_many_arguments)]
// `TxResult`'s error is LiteSVM's `FailedTransactionMetadata` (logs included); boxing it would
// only add noise to every test assertion.
#![allow(clippy::result_large_err)]

use anchor_lang::{AccountDeserialize, InstructionData, ToAccountMetas};
use k256::ecdsa::SigningKey;
use litesvm::types::{FailedTransactionMetadata, TransactionMetadata};
use litesvm::LiteSVM;
use solana_clock::Clock;
use solana_instruction::Instruction;
use solana_instruction_error::InstructionError;
use solana_keypair::Keypair;
use solana_program_pack::Pack;
use solana_signer::Signer;
use solana_transaction::Transaction;
use solana_transaction_error::TransactionError;

pub use anchor_lang::prelude::Pubkey;
pub use intent_escrow::crypto;
pub use intent_escrow::error::EscrowError;
pub use intent_escrow::state::{
    DomainConfig, EscrowConfig, Fill, Intent, IntentStatus, MintConfig, Order,
};
pub use intent_filler::{fill_auth_digest, FillRecord, FillerError};
pub use solver_registry::{RegistryError, SlashReason, Solver};

pub const ESCROW: Pubkey = intent_escrow::ID;
pub const REGISTRY: Pubkey = solver_registry::ID;
pub const FILLER: Pubkey = intent_filler::ID;
pub const TOKEN: Pubkey = spl_token_interface::ID;

/// This chain's domain id (Solana localnet, docs/specs/domains.md).
pub const ORIGIN: u64 = 1001;
pub const SUI_LOCALNET: u64 = 2001;
pub const SUI_TESTNET: u64 = 2002;
pub const DECIMALS: u8 = 6;
pub const MIN_STAKE: u64 = 1_000_000_000;
pub const BOND: u64 = 100_000_000;
pub const COOLDOWN: i64 = 3 * 24 * 3600;
pub const ROTATION_DELAY: i64 = 2 * 24 * 3600;
pub const GRACE: i64 = 3600;
pub const THRESHOLD: u8 = 3;
pub const N_ATTESTERS: usize = 5;
pub const T0: i64 = 1_750_000_000;
pub const AMOUNT: u64 = 1_000_000_000;

pub type TxResult = Result<TransactionMetadata, FailedTransactionMetadata>;

// ============================================================================ PDAs

pub fn pda(seeds: &[&[u8]], program: &Pubkey) -> Pubkey {
    Pubkey::find_program_address(seeds, program).0
}
pub fn config_pda() -> Pubkey {
    pda(&[b"config"], &ESCROW)
}
pub fn authority_pda() -> Pubkey {
    pda(&[b"authority"], &ESCROW)
}
pub fn mint_config_pda(mint: &Pubkey) -> Pubkey {
    pda(&[b"mint", mint.as_ref()], &ESCROW)
}
pub fn vault_pda(mint: &Pubkey) -> Pubkey {
    pda(&[b"vault", mint.as_ref()], &ESCROW)
}
pub fn domain_pda(domain: u64) -> Pubkey {
    pda(&[b"domain", &domain.to_le_bytes()], &ESCROW)
}
pub fn intent_pda(id: &[u8; 32]) -> Pubkey {
    pda(&[b"intent", id], &ESCROW)
}
pub fn registry_config_pda() -> Pubkey {
    pda(&[b"registry"], &REGISTRY)
}
pub fn registry_vault_pda() -> Pubkey {
    pda(&[b"stake_vault"], &REGISTRY)
}
pub fn solver_pda(authority: &Pubkey) -> Pubkey {
    pda(&[b"solver", authority.as_ref()], &REGISTRY)
}
pub fn bond_pda(id: &[u8; 32]) -> Pubkey {
    pda(&[b"bond", id], &REGISTRY)
}
pub fn fill_record_pda(id: &[u8; 32], solver: &[u8; 20]) -> Pubkey {
    pda(&[b"fill", id, solver], &FILLER)
}
fn programdata_pda(program: &Pubkey) -> Pubkey {
    pda(
        &[program.as_ref()],
        &solana_sdk_ids::bpf_loader_upgradeable::ID,
    )
}

// ============================================================================ attesters

pub struct Attester {
    pub key: SigningKey,
    pub addr: [u8; 20],
}

impl Attester {
    pub fn from_seed(seed: u64) -> Self {
        let mut bytes = [0u8; 32];
        bytes[..8].copy_from_slice(&seed.to_le_bytes());
        bytes[31] = 1;
        let digest = keccak_any(&bytes); // deterministic, valid scalar with overwhelming probability
        let key = SigningKey::from_slice(&digest).expect("valid secp256k1 scalar");
        let addr = address_of(&key);
        Self { key, addr }
    }

    /// 65-byte r || s || v signature over a 32-byte digest (low-s, v ∈ {27, 28}).
    pub fn sign(&self, digest: &[u8; 32]) -> [u8; 65] {
        let (sig, recid) = self.key.sign_prehash_recoverable(digest).expect("sign");
        let mut out = [0u8; 65];
        out[..64].copy_from_slice(&sig.to_bytes());
        out[64] = recid.to_byte() + 27;
        out
    }
}

/// keccak256 of arbitrary bytes on the host (sha3 crate via solana-keccak-hasher).
pub fn keccak_any(data: &[u8]) -> [u8; 32] {
    intent_escrow::crypto::keccak(data)
}

pub fn address_of(key: &SigningKey) -> [u8; 20] {
    let point = key.verifying_key().to_encoded_point(false);
    let mut pk = [0u8; 64];
    pk.copy_from_slice(&point.as_bytes()[1..65]);
    crypto::eth_address(&pk)
}

/// `n` attesters sorted by address (the committee order the programs require).
pub fn make_attesters(n: usize, salt: u64) -> Vec<Attester> {
    let mut v: Vec<Attester> = (0..n as u64)
        .map(|i| Attester::from_seed(salt * 1000 + i + 1))
        .collect();
    v.sort_by_key(|a| a.addr);
    v
}

// ============================================================================ environment

pub struct Env {
    pub svm: LiteSVM,
    pub admin: Keypair,
    pub user: Keypair,
    pub solver: Keypair,
    pub relayer: Keypair,
    pub mint: Pubkey,
    pub stake_mint: Pubkey,
    pub mint_authority: Keypair,
    pub attesters: Vec<Attester>,
    pub user_token: Pubkey,
    pub user_stake_token: Pubkey,
    pub solver_token: Pubkey,
    pub solver_stake_token: Pubkey,
    next_nonce: u64,
}

pub fn program_bytes(name: &str) -> Vec<u8> {
    let path = format!("{}/../target/deploy/{name}.so", env!("CARGO_MANIFEST_DIR"));
    std::fs::read(&path).unwrap_or_else(|e| panic!("{path}: {e}. Run `anchor build` first."))
}

impl Env {
    /// Full fixture: programs deployed and initialized, solver registered with 2 × MIN_STAKE.
    pub fn new() -> Self {
        Self::with_options(false)
    }

    /// `same_mint`: stake in the input mint (exercises the `dup` slash-recipient path).
    pub fn with_options(same_mint: bool) -> Self {
        let mut env = Self::deploy_only(same_mint);
        env.initialize_all();
        let solver = env.solver.insecure_clone();
        let st = env.solver_stake_token;
        env.send(
            &[env.ix_register(&solver.pubkey(), &st, 2 * MIN_STAKE)],
            &[&solver],
        )
        .expect("register solver");
        env
    }

    /// Programs deployed, mints and accounts funded, nothing initialized.
    pub fn deploy_only(same_mint: bool) -> Self {
        let mut svm = LiteSVM::new();
        let admin = Keypair::new();
        for (id, name) in [
            (ESCROW, "intent_escrow"),
            (REGISTRY, "solver_registry"),
            (FILLER, "intent_filler"),
        ] {
            svm.add_program(id, &program_bytes(name))
                .expect("load program");
            set_upgrade_authority(&mut svm, &id, Some(admin.pubkey()));
        }
        let mut clock: Clock = svm.get_sysvar();
        clock.unix_timestamp = T0;
        svm.set_sysvar(&clock);

        let (user, solver, relayer, mint_authority) = (
            Keypair::new(),
            Keypair::new(),
            Keypair::new(),
            Keypair::new(),
        );
        for k in [&admin, &user, &solver, &relayer, &mint_authority] {
            svm.airdrop(&k.pubkey(), 100_000_000_000).unwrap();
        }
        let mut env = Env {
            svm,
            admin,
            user,
            solver,
            relayer,
            mint: Pubkey::default(),
            stake_mint: Pubkey::default(),
            mint_authority,
            attesters: make_attesters(N_ATTESTERS, 1),
            user_token: Pubkey::default(),
            user_stake_token: Pubkey::default(),
            solver_token: Pubkey::default(),
            solver_stake_token: Pubkey::default(),
            next_nonce: 1,
        };
        env.mint = env.create_mint();
        env.stake_mint = if same_mint {
            env.mint
        } else {
            env.create_mint()
        };
        let (u, s) = (env.user.pubkey(), env.solver.pubkey());
        env.user_token = env.create_token_account(&env.mint.clone(), &u);
        env.solver_token = env.create_token_account(&env.mint.clone(), &s);
        env.user_stake_token = if same_mint {
            env.user_token
        } else {
            env.create_token_account(&env.stake_mint.clone(), &u)
        };
        env.solver_stake_token = if same_mint {
            env.solver_token
        } else {
            env.create_token_account(&env.stake_mint.clone(), &s)
        };
        env.mint_to(
            &env.mint.clone(),
            &env.user_token.clone(),
            1_000_000 * 1_000_000,
        );
        env.mint_to(
            &env.stake_mint.clone(),
            &env.solver_stake_token.clone(),
            10_000 * 1_000_000,
        );
        env
    }

    pub fn initialize_all(&mut self) {
        let admin = self.admin.insecure_clone();
        let committee: Vec<[u8; 20]> = self.attesters.iter().map(|a| a.addr).collect();
        let ixs = vec![
            self.ix_registry_initialize(&admin.pubkey(), MIN_STAKE, BOND, COOLDOWN),
            self.ix_escrow_initialize(
                &admin.pubkey(),
                ORIGIN,
                committee,
                THRESHOLD,
                ROTATION_DELAY,
                GRACE,
            ),
            self.ix_bind_escrow(&admin.pubkey(), authority_pda()),
            self.ix_set_input_mint(&admin.pubkey(), &self.mint.clone(), true),
            self.ix_set_domain(&admin.pubkey(), SUI_LOCALNET, true),
            self.ix_set_domain(&admin.pubkey(), SUI_TESTNET, true),
        ];
        for ix in ixs {
            self.send(&[ix], &[&admin]).expect("init");
        }
    }

    // ------------------------------------------------------------------ chain helpers

    pub fn send(&mut self, ixs: &[Instruction], signers: &[&Keypair]) -> TxResult {
        let payer = signers[0].pubkey();
        let tx = Transaction::new_signed_with_payer(
            ixs,
            Some(&payer),
            signers,
            self.svm.latest_blockhash(),
        );
        let res = self.svm.send_transaction(tx);
        self.svm.expire_blockhash();
        res
    }

    pub fn now(&self) -> i64 {
        self.svm.get_sysvar::<Clock>().unix_timestamp
    }

    pub fn warp_to(&mut self, ts: i64) {
        let mut c: Clock = self.svm.get_sysvar();
        c.unix_timestamp = ts;
        c.slot += 1;
        self.svm.set_sysvar(&c);
    }

    pub fn warp_by(&mut self, dt: i64) {
        let t = self.now() + dt;
        self.warp_to(t);
    }

    pub fn create_mint(&mut self) -> Pubkey {
        let mint = Keypair::new();
        let auth = self.mint_authority.insecure_clone();
        let len = spl_token_interface::state::Mint::LEN;
        let ixs = [
            solana_system_interface::instruction::create_account(
                &auth.pubkey(),
                &mint.pubkey(),
                self.svm.minimum_balance_for_rent_exemption(len),
                len as u64,
                &TOKEN,
            ),
            spl_token_interface::instruction::initialize_mint2(
                &TOKEN,
                &mint.pubkey(),
                &auth.pubkey(),
                None,
                DECIMALS,
            )
            .unwrap(),
        ];
        self.send(&ixs, &[&auth, &mint]).expect("create mint");
        mint.pubkey()
    }

    pub fn create_token_account(&mut self, mint: &Pubkey, owner: &Pubkey) -> Pubkey {
        let acct = Keypair::new();
        let auth = self.mint_authority.insecure_clone();
        let len = spl_token_interface::state::Account::LEN;
        let ixs = [
            solana_system_interface::instruction::create_account(
                &auth.pubkey(),
                &acct.pubkey(),
                self.svm.minimum_balance_for_rent_exemption(len),
                len as u64,
                &TOKEN,
            ),
            spl_token_interface::instruction::initialize_account3(
                &TOKEN,
                &acct.pubkey(),
                mint,
                owner,
            )
            .unwrap(),
        ];
        self.send(&ixs, &[&auth, &acct])
            .expect("create token account");
        acct.pubkey()
    }

    pub fn mint_to(&mut self, mint: &Pubkey, to: &Pubkey, amount: u64) {
        let auth = self.mint_authority.insecure_clone();
        let ix = spl_token_interface::instruction::mint_to(
            &TOKEN,
            mint,
            to,
            &auth.pubkey(),
            &[],
            amount,
        )
        .unwrap();
        self.send(&[ix], &[&auth]).expect("mint_to");
    }

    pub fn balance(&self, token_account: &Pubkey) -> u64 {
        let a = self.svm.get_account(token_account).expect("token account");
        spl_token_interface::state::Account::unpack(&a.data)
            .unwrap()
            .amount
    }

    pub fn total_supply(&self, mint: &Pubkey) -> u64 {
        let a = self.svm.get_account(mint).expect("mint");
        spl_token_interface::state::Mint::unpack(&a.data)
            .unwrap()
            .supply
    }

    pub fn exists(&self, key: &Pubkey) -> bool {
        self.svm.get_account(key).is_some_and(|a| a.lamports > 0)
    }

    pub fn account<T: AccountDeserialize>(&self, key: &Pubkey) -> T {
        let a = self.svm.get_account(key).expect("account exists");
        T::try_deserialize(&mut a.data.as_slice()).expect("deserialize")
    }

    pub fn intent(&self, id: &[u8; 32]) -> Intent {
        self.account(&intent_pda(id))
    }
    pub fn escrow_config(&self) -> EscrowConfig {
        self.account(&config_pda())
    }
    pub fn mint_config(&self) -> MintConfig {
        self.account(&mint_config_pda(&self.mint))
    }
    pub fn solver_info(&self, solver: &Pubkey) -> Solver {
        self.account(&solver_pda(solver))
    }

    // ------------------------------------------------------------------ orders / fills

    pub fn order(&mut self, amount: u64) -> Order {
        let n = self.next_nonce;
        self.next_nonce += 1;
        self.order_with_nonce(amount, n)
    }

    pub fn order_with_nonce(&self, amount: u64, nonce: u64) -> Order {
        let now = self.now();
        Order {
            user: self.user.pubkey(),
            input_mint: self.mint,
            input_amount: amount,
            destination_domain: SUI_LOCALNET,
            output_token: keccak_any(b"sui:0x2::coin::USDC"),
            min_output_amount: amount,
            recipient: keccak_any(b"sui-recipient"),
            exclusive_solver: Pubkey::default(),
            nonce,
            open_deadline: now + 600,
            fill_deadline: now + 3600,
        }
    }

    pub fn id_of(&self, order: &Order) -> [u8; 32] {
        crypto::intent_id(&ESCROW, ORIGIN, order)
    }

    /// Opens `order` (relayer pays rent, user signs). Returns the intent id.
    pub fn open(&mut self, order: &Order) -> [u8; 32] {
        let id = self.id_of(order);
        let (relayer, user) = (self.relayer.insecure_clone(), self.user.insecure_clone());
        let ix = self.ix_open(&relayer.pubkey(), order, id, &self.user_token.clone());
        self.send(&[ix], &[&relayer, &user]).expect("open");
        id
    }

    pub fn claim_as(&mut self, solver: &Keypair, id: &[u8; 32]) -> TxResult {
        let ix = self.ix_claim(&solver.pubkey(), id);
        self.send(&[ix], &[solver])
    }

    pub fn open_and_claim(&mut self, order: &Order) -> [u8; 32] {
        let id = self.open(order);
        let solver = self.solver.insecure_clone();
        self.claim_as(&solver, &id).expect("claim");
        id
    }

    /// A fill that exactly satisfies `order`, by the default solver.
    pub fn fill(&self, id: &[u8; 32], order: &Order) -> Fill {
        Fill {
            intent_id: *id,
            escrow: ESCROW,
            destination_domain: order.destination_domain,
            destination_tx_ref: keccak_any(&[b"sui-tx".as_ref(), id.as_ref()].concat()),
            output_token: order.output_token,
            output_amount: order.min_output_amount,
            recipient: order.recipient,
            solver: self.solver.pubkey(),
            fill_timestamp: self.now() as u64,
        }
    }

    /// Signatures by the first `k` attesters (ascending address order).
    pub fn attest(&self, fill: &Fill, k: usize) -> Vec<[u8; 65]> {
        attest_with(&self.attesters[..k], fill, ORIGIN)
    }

    pub fn settle(&mut self, order: &Order, fill: &Fill, sigs: Vec<[u8; 65]>) -> TxResult {
        let caller = self.relayer.insecure_clone();
        let ix = self.ix_settle(
            &caller.pubkey(),
            order,
            fill,
            sigs,
            &self.solver_token.clone(),
        );
        self.send(&[ix], &[&caller])
    }

    // ------------------------------------------------------------------ instruction builders

    pub fn ix_registry_initialize(
        &self,
        admin: &Pubkey,
        min_stake: u64,
        bond: u64,
        cooldown: i64,
    ) -> Instruction {
        Instruction {
            program_id: REGISTRY,
            accounts: solver_registry::accounts::Initialize {
                admin: *admin,
                config: registry_config_pda(),
                stake_mint: self.stake_mint,
                vault: registry_vault_pda(),
                program: REGISTRY,
                program_data: programdata_pda(&REGISTRY),
                token_program: TOKEN,
                system_program: solana_sdk_ids::system_program::ID,
            }
            .to_account_metas(None),
            data: solver_registry::instruction::Initialize {
                min_stake,
                bond_per_intent: bond,
                withdrawal_cooldown: cooldown,
            }
            .data(),
        }
    }

    pub fn ix_bind_escrow(&self, admin: &Pubkey, escrow_authority: Pubkey) -> Instruction {
        Instruction {
            program_id: REGISTRY,
            accounts: solver_registry::accounts::AdminOnly {
                admin: *admin,
                config: registry_config_pda(),
            }
            .to_account_metas(None),
            data: solver_registry::instruction::BindEscrow { escrow_authority }.data(),
        }
    }

    pub fn ix_register(&self, solver: &Pubkey, from: &Pubkey, amount: u64) -> Instruction {
        Instruction {
            program_id: REGISTRY,
            accounts: solver_registry::accounts::Register {
                authority: *solver,
                config: registry_config_pda(),
                solver: solver_pda(solver),
                authority_token: *from,
                vault: registry_vault_pda(),
                stake_mint: self.stake_mint,
                token_program: TOKEN,
                system_program: solana_sdk_ids::system_program::ID,
            }
            .to_account_metas(None),
            data: solver_registry::instruction::Register { amount }.data(),
        }
    }

    pub fn ix_add_stake(&self, solver: &Pubkey, from: &Pubkey, amount: u64) -> Instruction {
        Instruction {
            program_id: REGISTRY,
            accounts: solver_registry::accounts::AddStake {
                authority: *solver,
                config: registry_config_pda(),
                solver: solver_pda(solver),
                authority_token: *from,
                vault: registry_vault_pda(),
                stake_mint: self.stake_mint,
                token_program: TOKEN,
            }
            .to_account_metas(None),
            data: solver_registry::instruction::AddStake { amount }.data(),
        }
    }

    pub fn ix_request_withdrawal(&self, solver: &Pubkey, amount: u64) -> Instruction {
        Instruction {
            program_id: REGISTRY,
            accounts: solver_registry::accounts::SolverOnly {
                authority: *solver,
                config: registry_config_pda(),
                solver: solver_pda(solver),
            }
            .to_account_metas(None),
            data: solver_registry::instruction::RequestWithdrawal { amount }.data(),
        }
    }

    pub fn ix_withdraw(&self, solver: &Pubkey, to: &Pubkey) -> Instruction {
        Instruction {
            program_id: REGISTRY,
            accounts: solver_registry::accounts::Withdraw {
                authority: *solver,
                config: registry_config_pda(),
                solver: solver_pda(solver),
                authority_token: *to,
                vault: registry_vault_pda(),
                stake_mint: self.stake_mint,
                token_program: TOKEN,
            }
            .to_account_metas(None),
            data: solver_registry::instruction::Withdraw {}.data(),
        }
    }

    pub fn ix_escrow_initialize(
        &self,
        admin: &Pubkey,
        origin_domain: u64,
        signers: Vec<[u8; 20]>,
        threshold: u8,
        rotation_delay: i64,
        settlement_grace: i64,
    ) -> Instruction {
        Instruction {
            program_id: ESCROW,
            accounts: intent_escrow::accounts::Initialize {
                admin: *admin,
                config: config_pda(),
                authority: authority_pda(),
                program: ESCROW,
                program_data: programdata_pda(&ESCROW),
                system_program: solana_sdk_ids::system_program::ID,
            }
            .to_account_metas(None),
            data: intent_escrow::instruction::Initialize {
                origin_domain,
                signers,
                threshold,
                rotation_delay,
                settlement_grace,
            }
            .data(),
        }
    }

    pub fn ix_admin<T: InstructionData>(&self, admin: &Pubkey, data: T) -> Instruction {
        Instruction {
            program_id: ESCROW,
            accounts: intent_escrow::accounts::AdminConfig {
                admin: *admin,
                config: config_pda(),
            }
            .to_account_metas(None),
            data: data.data(),
        }
    }

    pub fn ix_accept_admin(&self, pending: &Pubkey) -> Instruction {
        Instruction {
            program_id: ESCROW,
            accounts: intent_escrow::accounts::AcceptAdmin {
                pending_admin: *pending,
                config: config_pda(),
            }
            .to_account_metas(None),
            data: intent_escrow::instruction::AcceptAdmin {}.data(),
        }
    }

    pub fn ix_execute_committee(&self) -> Instruction {
        Instruction {
            program_id: ESCROW,
            accounts: intent_escrow::accounts::ExecuteCommittee {
                config: config_pda(),
            }
            .to_account_metas(None),
            data: intent_escrow::instruction::ExecuteCommittee {}.data(),
        }
    }

    pub fn ix_set_input_mint(&self, admin: &Pubkey, mint: &Pubkey, enabled: bool) -> Instruction {
        Instruction {
            program_id: ESCROW,
            accounts: intent_escrow::accounts::SetMint {
                admin: *admin,
                config: config_pda(),
                mint: *mint,
                mint_config: mint_config_pda(mint),
                vault: vault_pda(mint),
                authority: authority_pda(),
                token_program: TOKEN,
                system_program: solana_sdk_ids::system_program::ID,
            }
            .to_account_metas(None),
            data: intent_escrow::instruction::SetInputMint { enabled }.data(),
        }
    }

    pub fn ix_set_domain(&self, admin: &Pubkey, domain: u64, supported: bool) -> Instruction {
        Instruction {
            program_id: ESCROW,
            accounts: intent_escrow::accounts::SetDomain {
                admin: *admin,
                config: config_pda(),
                domain_config: domain_pda(domain),
                system_program: solana_sdk_ids::system_program::ID,
            }
            .to_account_metas(None),
            data: intent_escrow::instruction::SetDestinationDomain { domain, supported }.data(),
        }
    }

    pub fn ix_open(
        &self,
        payer: &Pubkey,
        order: &Order,
        intent_id: [u8; 32],
        user_token: &Pubkey,
    ) -> Instruction {
        Instruction {
            program_id: ESCROW,
            accounts: intent_escrow::accounts::Open {
                payer: *payer,
                user: order.user,
                config: config_pda(),
                mint_config: mint_config_pda(&order.input_mint),
                domain_config: domain_pda(order.destination_domain),
                intent: intent_pda(&intent_id),
                user_token: *user_token,
                vault: vault_pda(&order.input_mint),
                mint: order.input_mint,
                token_program: TOKEN,
                system_program: solana_sdk_ids::system_program::ID,
            }
            .to_account_metas(None),
            data: intent_escrow::instruction::Open {
                order: *order,
                intent_id,
            }
            .data(),
        }
    }

    pub fn ix_claim(&self, solver: &Pubkey, id: &[u8; 32]) -> Instruction {
        Instruction {
            program_id: ESCROW,
            accounts: intent_escrow::accounts::Claim {
                solver: *solver,
                config: config_pda(),
                intent: intent_pda(id),
                authority: authority_pda(),
                registry_config: registry_config_pda(),
                registry_solver: solver_pda(solver),
                bond: bond_pda(id),
                registry_program: REGISTRY,
                system_program: solana_sdk_ids::system_program::ID,
            }
            .to_account_metas(None),
            data: intent_escrow::instruction::Claim {}.data(),
        }
    }

    pub fn ix_settle(
        &self,
        caller: &Pubkey,
        order: &Order,
        fill: &Fill,
        signatures: Vec<[u8; 65]>,
        solver_token: &Pubkey,
    ) -> Instruction {
        let id = self.id_of(order);
        let solver = self.intent(&id).solver;
        Instruction {
            program_id: ESCROW,
            accounts: intent_escrow::accounts::Settle {
                caller: *caller,
                config: config_pda(),
                intent: intent_pda(&id),
                mint_config: mint_config_pda(&order.input_mint),
                vault: vault_pda(&order.input_mint),
                solver_token: *solver_token,
                mint: order.input_mint,
                authority: authority_pda(),
                registry_config: registry_config_pda(),
                registry_solver: solver_pda(&solver),
                bond: bond_pda(&id),
                solver_authority: solver,
                registry_program: REGISTRY,
                token_program: TOKEN,
            }
            .to_account_metas(None),
            data: intent_escrow::instruction::Settle {
                fill: *fill,
                signatures,
            }
            .data(),
        }
    }

    fn refund_and_slash_accounts(
        &self,
        caller: &Pubkey,
        order: &Order,
    ) -> Vec<anchor_lang::prelude::AccountMeta> {
        let id = self.id_of(order);
        let solver = self.intent(&id).solver;
        intent_escrow::accounts::RefundAndSlash {
            caller: *caller,
            config: config_pda(),
            intent: intent_pda(&id),
            mint_config: mint_config_pda(&order.input_mint),
            vault: vault_pda(&order.input_mint),
            user_token: self.user_token,
            mint: order.input_mint,
            user_stake_token: self.user_stake_token,
            stake_mint: self.stake_mint,
            authority: authority_pda(),
            registry_config: registry_config_pda(),
            registry_solver: solver_pda(&solver),
            bond: bond_pda(&id),
            registry_vault: registry_vault_pda(),
            solver_authority: solver,
            registry_program: REGISTRY,
            token_program: TOKEN,
        }
        .to_account_metas(None)
    }

    pub fn ix_report_invalid_fill(
        &self,
        caller: &Pubkey,
        order: &Order,
        fill: &Fill,
        sigs: Vec<[u8; 65]>,
    ) -> Instruction {
        Instruction {
            program_id: ESCROW,
            accounts: self.refund_and_slash_accounts(caller, order),
            data: intent_escrow::instruction::ReportInvalidFill {
                fill: *fill,
                signatures: sigs,
            }
            .data(),
        }
    }

    pub fn ix_refund_claimed(&self, caller: &Pubkey, order: &Order) -> Instruction {
        Instruction {
            program_id: ESCROW,
            accounts: self.refund_and_slash_accounts(caller, order),
            data: intent_escrow::instruction::RefundClaimed {}.data(),
        }
    }

    pub fn ix_refund(&self, caller: &Pubkey, order: &Order, user_token: &Pubkey) -> Instruction {
        let id = self.id_of(order);
        Instruction {
            program_id: ESCROW,
            accounts: intent_escrow::accounts::Refund {
                caller: *caller,
                config: config_pda(),
                intent: intent_pda(&id),
                mint_config: mint_config_pda(&order.input_mint),
                vault: vault_pda(&order.input_mint),
                user_token: *user_token,
                mint: order.input_mint,
                authority: authority_pda(),
                token_program: TOKEN,
            }
            .to_account_metas(None),
            data: intent_escrow::instruction::Refund {}.data(),
        }
    }

    pub fn ix_cancel(&self, user: &Pubkey, order: &Order, user_token: &Pubkey) -> Instruction {
        let id = self.id_of(order);
        Instruction {
            program_id: ESCROW,
            accounts: intent_escrow::accounts::Cancel {
                user: *user,
                config: config_pda(),
                intent: intent_pda(&id),
                mint_config: mint_config_pda(&order.input_mint),
                vault: vault_pda(&order.input_mint),
                user_token: *user_token,
                mint: order.input_mint,
                authority: authority_pda(),
                token_program: TOKEN,
            }
            .to_account_metas(None),
            data: intent_escrow::instruction::Cancel {}.data(),
        }
    }
}

impl Env {
    /// Cheap copy of the whole chain state and fixture (for per-case fuzz setup).
    pub fn fork(&self) -> Self {
        Env {
            svm: self.svm.clone(),
            admin: self.admin.insecure_clone(),
            user: self.user.insecure_clone(),
            solver: self.solver.insecure_clone(),
            relayer: self.relayer.insecure_clone(),
            mint: self.mint,
            stake_mint: self.stake_mint,
            mint_authority: self.mint_authority.insecure_clone(),
            attesters: self
                .attesters
                .iter()
                .map(|a| Attester {
                    key: a.key.clone(),
                    addr: a.addr,
                })
                .collect(),
            user_token: self.user_token,
            user_stake_token: self.user_stake_token,
            solver_token: self.solver_token,
            solver_stake_token: self.solver_stake_token,
            next_nonce: self.next_nonce,
        }
    }
}

impl Default for Env {
    fn default() -> Self {
        Self::new()
    }
}

pub fn attest_with(attesters: &[Attester], fill: &Fill, origin: u64) -> Vec<[u8; 65]> {
    let d = crypto::fill_digest(origin, fill);
    attesters.iter().map(|a| a.sign(&d)).collect()
}

/// Rewrites the upgradeable-loader ProgramData header so `upgrade_authority_address = authority`.
/// Layout (bincode): u32 tag = 3, u64 slot, Option<Pubkey> (1 byte tag + 32 bytes).
pub fn set_upgrade_authority(svm: &mut LiteSVM, program: &Pubkey, authority: Option<Pubkey>) {
    let key = programdata_pda(program);
    let mut acct = svm.get_account(&key).expect("programdata");
    assert_eq!(&acct.data[..4], &3u32.to_le_bytes(), "ProgramData tag");
    match authority {
        Some(a) => {
            acct.data[12] = 1;
            acct.data[13..45].copy_from_slice(a.as_ref());
        }
        None => {
            acct.data[12] = 0;
            acct.data[13..45].fill(0);
        }
    }
    svm.set_account(key, acct).expect("set programdata");
}

// ============================================================================ assertions

/// Custom program error code (Anchor `#[error_code]` → 6000 + index) or built-in Anchor code.
pub fn error_code(res: &TxResult) -> Option<u32> {
    match res {
        Ok(_) => None,
        Err(f) => match &f.err {
            TransactionError::InstructionError(_, InstructionError::Custom(c)) => Some(*c),
            _ => None,
        },
    }
}

#[track_caller]
pub fn assert_err(res: TxResult, expected: impl Into<u32>) {
    let expected = expected.into();
    match &res {
        Ok(_) => panic!("expected error {expected}, transaction succeeded"),
        Err(f) => {
            let got = error_code(&res);
            assert_eq!(
                got,
                Some(expected),
                "error mismatch: {:?}\nlogs:\n{}",
                f.err,
                f.meta.logs.join("\n")
            );
        }
    }
}

/// Anchor built-in error codes (anchor_lang::error::ErrorCode) used by constraint checks.
pub fn anchor(code: anchor_lang::error::ErrorCode) -> u32 {
    code.into()
}

#[track_caller]
pub fn assert_fails(res: TxResult) {
    assert!(res.is_err(), "expected failure, transaction succeeded");
}
