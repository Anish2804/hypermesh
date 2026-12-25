//! `hm-svm-sim` against Raydium's mainnet program and a real pool (scripts/record-raydium.py), with
//! random balances, fees and amounts.

use std::str::FromStr;

use anchor_lang::prelude::Pubkey;
use base64::prelude::{Engine, BASE64_STANDARD};
use hm_svm_sim::Pool;
use litesvm::LiteSVM;
use proptest::prelude::*;
use proptest::test_runner::{Config, TestRunner};
use solana_account::Account;
use solana_clock::Clock;
use solana_instruction::{AccountMeta, Instruction};
use solana_keypair::Keypair;
use solana_signer::Signer;
use solana_transaction::Transaction;

const PROGRAM: &str = "CPMMoo8L3F4NbTegBCKVNunggL7H1ZpdTHKxQB5qKP1C";
/// sha256("global:swap_base_input")[..8]
const SWAP_BASE_INPUT: [u8; 8] = [143, 190, 90, 218, 196, 30, 51, 222];
/// Almost half of the random cases are swaps that the program refuses.
const CASES: u32 = 20_000;

fn key(text: &str) -> Pubkey {
    Pubkey::from_str(text).unwrap()
}

struct Recorded {
    address: Pubkey,
    account: Account,
}

fn recorded(name: &str) -> Recorded {
    let all: serde_json::Value =
        serde_json::from_str(include_str!("../../fixtures/raydium/accounts.json")).unwrap();
    let entry = &all[name];
    Recorded {
        address: key(entry["address"].as_str().unwrap()),
        account: Account {
            lamports: entry["lamports"].as_u64().unwrap(),
            data: BASE64_STANDARD
                .decode(entry["data"].as_str().unwrap())
                .unwrap(),
            owner: key(entry["owner"].as_str().unwrap()),
            executable: false,
            rent_epoch: u64::MAX,
        },
    }
}

/// A token account like `like`, with another balance and owner. Wrapped SOL is backed by lamports.
fn token_account(like: &Account, amount: u64, owner: Option<Pubkey>) -> Account {
    let mut account = like.clone();
    account.data[64..72].copy_from_slice(&amount.to_le_bytes());
    if let Some(owner) = owner {
        account.data[32..64].copy_from_slice(owner.as_ref());
    }
    account.lamports = 10_000_000 + amount;
    if account.data[109] == 1 {
        // The rent reserve of a native account.
        account.data[113..121].copy_from_slice(&10_000_000u64.to_le_bytes());
    }
    account
}

#[derive(Debug, Clone)]
struct Case {
    vaults: [u64; 2],
    owed: u64,
    amount: u64,
    token0_in: bool,
    trade_fee: u64,
    creator_fee: u64,
    creator_fee_on: u8,
    creator_fee_enabled: bool,
}

fn magnitude(bits: u32) -> impl Strategy<Value = u64> {
    (1..=bits, any::<u64>())
        .prop_map(|(bits, seed)| 1 << (bits - 1) | seed & ((1 << (bits - 1)) - 1))
}

fn cases() -> impl Strategy<Value = Case> {
    let rate = |max: u64| prop_oneof![1 => Just(0), 7 => 1..max];
    (
        [magnitude(60), magnitude(60)],
        0..1_000u64,
        magnitude(60),
        any::<bool>(),
        rate(100_000),
        rate(50_000),
        0..3u8,
        any::<bool>(),
    )
        .prop_map(
            |(vaults, owed, amount, token0_in, trade_fee, creator_fee, on, enabled)| Case {
                vaults,
                owed,
                amount,
                token0_in,
                trade_fee,
                creator_fee,
                creator_fee_on: on,
                creator_fee_enabled: enabled,
            },
        )
}

#[test]
fn raydium_quotes_match_the_mainnet_program() {
    let program = key(PROGRAM);
    let mut base = LiteSVM::new()
        .with_sigverify(false)
        .with_transaction_history(0);
    base.add_program(program, include_bytes!("../../fixtures/raydium/cp_swap.so"))
        .unwrap();
    base.set_sysvar(&Clock {
        unix_timestamp: 1_798_190_000,
        ..Clock::default()
    });
    let payer = Keypair::new();
    base.airdrop(&payer.pubkey(), 1_000_000_000_000).unwrap();
    let names = [
        "config",
        "pool",
        "observation",
        "vault0",
        "vault1",
        "mint0",
        "mint1",
    ];
    let [config, pool, observation, vault0, vault1, mint0, mint1] = names.map(recorded);
    for fixed in [&observation, &mint0, &mint1] {
        base.set_account(fixed.address, fixed.account.clone())
            .unwrap();
    }
    let authority = Pubkey::find_program_address(&[b"vault_and_lp_mint_auth_seed"], &program).0;
    let user = [Pubkey::new_unique(), Pubkey::new_unique()];
    let (vaults, mints) = ([&vault0, &vault1], [&mint0, &mint1]);

    let svm = std::cell::RefCell::new(base);
    let (swapped, refused) = (std::cell::Cell::new(0u32), std::cell::Cell::new(0u32));
    let mut runner = TestRunner::new(Config {
        cases: std::env::var("RAYDIUM_CASES").map_or(CASES, |n| n.parse().unwrap()),
        failure_persistence: None,
        ..Config::default()
    });
    runner
        .run(&cases(), |case| {
            let mut svm = svm.borrow_mut();
            let mut pool_account = pool.account.clone();
            // Protocol, fund and creator fees that are still in the vaults.
            for at in [341, 349, 357, 365, 397, 405] {
                pool_account.data[at..at + 8].copy_from_slice(&case.owed.to_le_bytes());
            }
            pool_account.data[389] = case.creator_fee_on;
            pool_account.data[390] = case.creator_fee_enabled.into();
            let mut config_account = config.account.clone();
            config_account.data[12..20].copy_from_slice(&case.trade_fee.to_le_bytes());
            config_account.data[108..116].copy_from_slice(&case.creator_fee.to_le_bytes());

            let quote = Pool::read(&pool_account.data, &config_account.data, case.vaults)
                .and_then(|pool| pool.quote(case.token0_in, case.amount));

            svm.set_account(pool.address, pool_account).unwrap();
            svm.set_account(config.address, config_account).unwrap();
            let (from, to) = if case.token0_in { (0, 1) } else { (1, 0) };
            for i in [0, 1] {
                let vault = token_account(&vaults[i].account, case.vaults[i], None);
                svm.set_account(vaults[i].address, vault).unwrap();
                let held = if i == from { case.amount } else { 0 };
                let account = token_account(&vaults[i].account, held, Some(payer.pubkey()));
                svm.set_account(user[i], account).unwrap();
            }
            let token = spl_token_interface::ID;
            let mut data = SWAP_BASE_INPUT.to_vec();
            data.extend(case.amount.to_le_bytes());
            data.extend(0u64.to_le_bytes());
            let instruction = Instruction {
                program_id: program,
                accounts: vec![
                    AccountMeta::new(payer.pubkey(), true),
                    AccountMeta::new_readonly(authority, false),
                    AccountMeta::new_readonly(config.address, false),
                    AccountMeta::new(pool.address, false),
                    AccountMeta::new(user[from], false),
                    AccountMeta::new(user[to], false),
                    AccountMeta::new(vaults[from].address, false),
                    AccountMeta::new(vaults[to].address, false),
                    AccountMeta::new_readonly(token, false),
                    AccountMeta::new_readonly(token, false),
                    AccountMeta::new_readonly(mints[from].address, false),
                    AccountMeta::new_readonly(mints[to].address, false),
                    AccountMeta::new(observation.address, false),
                ],
                data,
            };
            let hash = svm.latest_blockhash();
            let payer_key = payer.pubkey();
            let tx = Transaction::new_signed_with_payer(
                &[instruction],
                Some(&payer_key),
                &[&payer],
                hash,
            );
            let result = svm.send_transaction(tx);
            let received = result.as_ref().ok().map(|_| {
                let account = svm.get_account(&user[to]).unwrap();
                u64::from_le_bytes(account.data[64..72].try_into().unwrap())
            });
            prop_assert_eq!(quote, received, "{:?}", result.err().map(|e| e.meta.logs));
            let count = if received.is_some() {
                &swapped
            } else {
                &refused
            };
            count.set(count.get() + 1);
            Ok(())
        })
        .unwrap();
    println!("{} swaps, {} refused by both", swapped.get(), refused.get());
    if std::env::var("RAYDIUM_CASES").is_err() {
        assert!(swapped.get() >= 10_000);
    }
}
