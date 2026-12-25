//! Solana side: reads `FillRecord` accounts and submits `intent_filler::fill`.
//!
//! Uses plain JSON-RPC and hand-encoded instructions, so the services don't pull in the Solana
//! client stack or the Anchor workspace. The end-to-end suite runs it against the real program.

use std::time::Duration;

use alloy::primitives::{Address, B256};
use alloy::signers::local::PrivateKeySigner;
use base64::{Engine, engine::general_purpose::STANDARD as BASE64};
use hm_types::ObservedFill;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use solana_instruction::{AccountMeta, Instruction};
use solana_keypair::Keypair;
use solana_pubkey::Pubkey;
use solana_signer::Signer;
use solana_transaction::Transaction;

use crate::{ChainError, FillRequest, Result, authorize};

/// SPL Token program (classic).
pub const TOKEN_PROGRAM: Pubkey =
    Pubkey::from_str_const("TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA");
/// SPL associated token account program.
pub const ATA_PROGRAM: Pubkey =
    Pubkey::from_str_const("ATokenGPvbdGVxr1b2hvZbsiqW5xWH25efTNsLJA8knL");
const SYSTEM_PROGRAM: Pubkey = Pubkey::new_from_array([0; 32]);
/// Size of an SPL token account.
const TOKEN_ACCOUNT_LEN: u64 = 165;
/// Discriminator, seven fields: see `contracts/solana/programs/intent_filler`.
const RECORD_LEN: usize = 8 + 32 + 20 + 32 + 32 + 8 + 32 + 8;
const CONFIRM_ATTEMPTS: u32 = 120;
const CONFIRM_INTERVAL: Duration = Duration::from_millis(500);

/// Minimal JSON-RPC client.
#[derive(Debug, Clone)]
pub struct SolanaRpc {
    url: String,
    http: reqwest::Client,
}

/// A raw account.
#[derive(Debug, Clone)]
pub struct Account {
    /// Owner program.
    pub owner: Pubkey,
    /// Data bytes.
    pub data: Vec<u8>,
}

impl SolanaRpc {
    /// Client for the node at `url`.
    pub fn new(url: impl Into<String>) -> Self {
        Self {
            url: url.into(),
            http: reqwest::Client::new(),
        }
    }

    /// Calls a JSON-RPC method.
    pub async fn call(&self, method: &str, params: Value) -> Result<Value> {
        let body = json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params});
        let send = self
            .http
            .post(&self.url)
            .timeout(Duration::from_secs(20))
            .json(&body)
            .send();
        let mut reply: Value = async { send.await?.json().await }
            .await
            // The URL can hold an API key, so it never goes into an error message.
            .map_err(|e: reqwest::Error| ChainError::Rpc(e.without_url().to_string()))?;
        if let Some(error) = reply.get("error") {
            return Err(ChainError::Rpc(format!("{method}: {error}")));
        }
        Ok(reply["result"].take())
    }

    /// Account data at a commitment level, or `None` if it doesn't exist.
    pub async fn account(&self, key: &Pubkey, commitment: &str) -> Result<Option<Account>> {
        let options = json!({"encoding": "base64", "commitment": commitment});
        let reply = self
            .call("getAccountInfo", json!([key.to_string(), options]))
            .await?;
        let value = &reply["value"];
        if value.is_null() {
            return Ok(None);
        }
        let malformed = || ChainError::Data(format!("account {key}"));
        let owner = value["owner"].as_str().ok_or_else(malformed)?;
        let data = value["data"][0].as_str().ok_or_else(malformed)?;
        Ok(Some(Account {
            owner: owner.parse().map_err(|_| malformed())?,
            data: BASE64.decode(data).map_err(|_| malformed())?,
        }))
    }

    /// Lamports that make an account of `len` bytes rent-exempt.
    pub async fn rent_exemption(&self, len: u64) -> Result<u64> {
        self.call("getMinimumBalanceForRentExemption", json!([len]))
            .await?
            .as_u64()
            .ok_or_else(|| ChainError::Data("rent".into()))
    }

    /// Test clusters only: asks the faucet for lamports and waits for them.
    pub async fn airdrop(&self, to: &Pubkey, lamports: u64) -> Result<()> {
        let signature = self
            .call("requestAirdrop", json!([to.to_string(), lamports]))
            .await?;
        self.confirm(signature.as_str().unwrap_or_default()).await
    }

    /// Signs with `signers` (the first pays), sends, and waits for the `confirmed` level.
    pub async fn send(&self, instructions: &[Instruction], signers: &[&Keypair]) -> Result<()> {
        let payer = signers
            .first()
            .ok_or_else(|| ChainError::Config("no signer".into()))?;
        let latest = self
            .call("getLatestBlockhash", json!([{"commitment": "confirmed"}]))
            .await?;
        let blockhash = latest["value"]["blockhash"]
            .as_str()
            .and_then(|h| h.parse().ok())
            .ok_or_else(|| ChainError::Data("blockhash".into()))?;
        let tx = Transaction::new_signed_with_payer(
            instructions,
            Some(&payer.pubkey()),
            signers,
            blockhash,
        );
        let bytes = bincode::serialize(&tx).map_err(|e| ChainError::Data(e.to_string()))?;
        let options = json!({"encoding": "base64", "preflightCommitment": "confirmed"});
        let signature = self
            .call("sendTransaction", json!([BASE64.encode(bytes), options]))
            .await
            .map_err(|e| match e {
                // Preflight simulation failures come back as RPC errors.
                ChainError::Rpc(m) if m.contains("-32002") => ChainError::Rejected(m),
                other => other,
            })?;
        self.confirm(signature.as_str().unwrap_or_default()).await
    }

    async fn confirm(&self, signature: &str) -> Result<()> {
        for _ in 0..CONFIRM_ATTEMPTS {
            let reply = self
                .call("getSignatureStatuses", json!([[signature]]))
                .await?;
            let status = &reply["value"][0];
            if !status["err"].is_null() {
                return Err(ChainError::Rejected(status["err"].to_string()));
            }
            if matches!(
                status["confirmationStatus"].as_str(),
                Some("confirmed" | "finalized")
            ) {
                return Ok(());
            }
            tokio::time::sleep(CONFIRM_INTERVAL).await;
        }
        Err(ChainError::Rpc(format!("{signature} not confirmed")))
    }
}

/// Reads fills.
#[derive(Debug, Clone)]
pub struct SolanaReader {
    /// Node to read from. Each attester should use its own.
    pub rpc: SolanaRpc,
    /// `intent_filler` program id.
    pub program: Pubkey,
}

impl SolanaReader {
    /// Address of the record of `solver`'s fill of `intent_id`.
    pub fn record_address(&self, intent_id: B256, solver: Address) -> Pubkey {
        let seeds: [&[u8]; 3] = [b"fill", intent_id.as_slice(), solver.as_slice()];
        Pubkey::find_program_address(&seeds, &self.program).0
    }

    /// The finalized fill record at `address`, if there is one.
    pub async fn record(&self, address: &Pubkey) -> Result<Option<ObservedFill>> {
        let Some(account) = self.rpc.account(address, "finalized").await? else {
            return Ok(None);
        };
        // Lamports can be sent to the address before the fill; only the program creates a record.
        if account.owner != self.program {
            return Ok(None);
        }
        parse_record(&account.data, *address).map(Some)
    }

    /// The finalized fill, if any.
    pub async fn observe(&self, intent_id: B256, solver: Address) -> Result<Option<ObservedFill>> {
        let address = self.record_address(intent_id, solver);
        let Some(fill) = self.record(&address).await? else {
            return Ok(None);
        };
        if (fill.intent_id, fill.solver) != (intent_id, solver) {
            return Err(ChainError::Data(format!(
                "record {address} has another key"
            )));
        }
        Ok(Some(fill))
    }
}

/// First eight bytes of the hash that Anchor puts before accounts, events and instruction data.
pub fn discriminator(name: &str) -> [u8; 8] {
    let mut out = [0; 8];
    out.copy_from_slice(&Sha256::digest(name.as_bytes())[..8]);
    out
}

fn parse_record(data: &[u8], address: Pubkey) -> Result<ObservedFill> {
    let malformed = || ChainError::Data(format!("fill record {address}"));
    if data.len() < RECORD_LEN || data[..8] != discriminator("account:FillRecord") {
        return Err(malformed());
    }
    let u64_at = |at: usize| {
        let mut bytes = [0; 8];
        bytes.copy_from_slice(&data[at..at + 8]);
        u64::from_le_bytes(bytes)
    };
    Ok(ObservedFill {
        intent_id: B256::from_slice(&data[8..40]),
        solver: Address::from_slice(&data[40..60]),
        // 60..92 is the filling account.
        output_token: B256::from_slice(&data[92..124]),
        output_amount: u64_at(124),
        recipient: B256::from_slice(&data[132..164]),
        // Written as i64; the cluster clock is never negative.
        timestamp: i64::try_from(u64_at(164))
            .map_err(|_| malformed())?
            .unsigned_abs(),
        tx_ref: B256::from(address.to_bytes()),
    })
}

/// Fills from one keypair, paying with one mint.
#[derive(Debug)]
pub struct SolanaFiller {
    /// Where to read and send.
    pub reader: SolanaReader,
    /// Owns the output tokens and pays fees and rent.
    pub keypair: Keypair,
    /// SPL mint this account can deliver.
    pub mint: B256,
}

impl SolanaFiller {
    /// See [`crate::Filler::already_filled`].
    pub async fn already_filled(&self, intent_id: B256, solver: Address) -> Result<bool> {
        let record = self.reader.record_address(intent_id, solver);
        let account = self.reader.rpc.account(&record, "confirmed").await?;
        Ok(account.is_some_and(|a| a.owner == self.reader.program))
    }

    /// See [`crate::Filler::fill`].
    pub async fn fill(&self, request: &FillRequest, solver: &PrivateKeySigner) -> Result<()> {
        if request.output_token != self.mint {
            return Err(ChainError::Config("mint not configured".into()));
        }
        let payer = self.keypair.pubkey();
        let mint = Pubkey::new_from_array(self.mint.0);
        let recipient = Pubkey::new_from_array(request.recipient.0);
        let ata = associated_token(&recipient, &mint);

        let existing = self.reader.rpc.account(&ata, "confirmed").await?;
        let usable = existing.is_none_or(|a| {
            a.owner == SYSTEM_PROGRAM || a.data.get(32..64) == Some(recipient.as_ref())
        });
        // A recipient can give its associated account away. Paying a fresh account it owns keeps
        // the solver from missing the deadline and losing its bond.
        let fresh = Keypair::new();
        let (to, mut instructions) = if usable {
            (ata, vec![create_ata(&payer, &recipient, &mint)])
        } else {
            let rent = self.reader.rpc.rent_exemption(TOKEN_ACCOUNT_LEN).await?;
            let create = create_token_account(&payer, &fresh.pubkey(), rent, &mint, &recipient);
            (fresh.pubkey(), create.to_vec())
        };

        let program = self.reader.program;
        let signature = authorize(
            solver,
            B256::from(program.to_bytes()),
            request.intent_id,
            B256::from(payer.to_bytes()),
        )?;
        let mut data = discriminator("global:fill").to_vec();
        data.extend_from_slice(request.intent_id.as_slice());
        data.extend_from_slice(solver.address().as_slice());
        data.extend_from_slice(&request.amount.to_le_bytes());
        data.extend_from_slice(&signature);
        let record = self
            .reader
            .record_address(request.intent_id, solver.address());
        instructions.push(Instruction {
            program_id: program,
            accounts: vec![
                AccountMeta::new(payer, true),
                AccountMeta::new_readonly(mint, false),
                AccountMeta::new(associated_token(&payer, &mint), false),
                AccountMeta::new_readonly(recipient, false),
                AccountMeta::new(to, false),
                AccountMeta::new(record, false),
                AccountMeta::new_readonly(TOKEN_PROGRAM, false),
                AccountMeta::new_readonly(SYSTEM_PROGRAM, false),
            ],
            data,
        });
        let mut signers = vec![&self.keypair];
        if !usable {
            signers.push(&fresh);
        }
        self.reader.rpc.send(&instructions, &signers).await
    }
}

/// Associated token account of `owner`.
pub fn associated_token(owner: &Pubkey, mint: &Pubkey) -> Pubkey {
    let seeds = [owner.as_ref(), TOKEN_PROGRAM.as_ref(), mint.as_ref()];
    Pubkey::find_program_address(&seeds, &ATA_PROGRAM).0
}

/// Creates the associated token account unless it exists.
pub fn create_ata(payer: &Pubkey, owner: &Pubkey, mint: &Pubkey) -> Instruction {
    Instruction {
        program_id: ATA_PROGRAM,
        accounts: vec![
            AccountMeta::new(*payer, true),
            AccountMeta::new(associated_token(owner, mint), false),
            AccountMeta::new_readonly(*owner, false),
            AccountMeta::new_readonly(*mint, false),
            AccountMeta::new_readonly(SYSTEM_PROGRAM, false),
            AccountMeta::new_readonly(TOKEN_PROGRAM, false),
        ],
        data: vec![1], // CreateIdempotent
    }
}

/// System `CreateAccount` for the token program.
fn create_account(payer: &Pubkey, account: &Pubkey, rent: u64, len: u64) -> Instruction {
    let mut data = 0u32.to_le_bytes().to_vec();
    data.extend_from_slice(&rent.to_le_bytes());
    data.extend_from_slice(&len.to_le_bytes());
    data.extend_from_slice(TOKEN_PROGRAM.as_ref());
    Instruction {
        program_id: SYSTEM_PROGRAM,
        accounts: vec![
            AccountMeta::new(*payer, true),
            AccountMeta::new(*account, true),
        ],
        data,
    }
}

fn create_token_account(
    payer: &Pubkey,
    account: &Pubkey,
    rent: u64,
    mint: &Pubkey,
    owner: &Pubkey,
) -> [Instruction; 2] {
    let mut data = vec![18]; // InitializeAccount3
    data.extend_from_slice(owner.as_ref());
    let accounts = vec![
        AccountMeta::new(*account, false),
        AccountMeta::new_readonly(*mint, false),
    ];
    let initialize = Instruction {
        program_id: TOKEN_PROGRAM,
        accounts,
        data,
    };
    [
        create_account(payer, account, rent, TOKEN_ACCOUNT_LEN),
        initialize,
    ]
}

/// Test clusters only: creates a 6-decimal mint and gives `supply` to `authority`.
pub async fn create_test_mint(rpc: &SolanaRpc, authority: &Keypair, supply: u64) -> Result<Pubkey> {
    const MINT_LEN: u64 = 82;
    let (mint, owner) = (Keypair::new(), authority.pubkey());
    let rent = rpc.rent_exemption(MINT_LEN).await?;
    let mut initialize = vec![20, 6]; // InitializeMint2, decimals
    initialize.extend_from_slice(owner.as_ref());
    initialize.push(0); // no freeze authority
    let mut mint_to = vec![7];
    mint_to.extend_from_slice(&supply.to_le_bytes());
    let key = mint.pubkey();
    let instructions = [
        create_account(&owner, &key, rent, MINT_LEN),
        Instruction {
            program_id: TOKEN_PROGRAM,
            accounts: vec![AccountMeta::new(key, false)],
            data: initialize,
        },
        create_ata(&owner, &owner, &key),
        Instruction {
            program_id: TOKEN_PROGRAM,
            accounts: vec![
                AccountMeta::new(key, false),
                AccountMeta::new(associated_token(&owner, &key), false),
                AccountMeta::new_readonly(owner, true),
            ],
            data: mint_to,
        },
    ];
    rpc.send(&instructions, &[authority, &mint]).await?;
    Ok(key)
}

/// Balance of a token account, 0 if it doesn't exist.
pub async fn token_balance(rpc: &SolanaRpc, account: &Pubkey) -> Result<u64> {
    let Some(account) = rpc.account(account, "confirmed").await? else {
        return Ok(0);
    };
    let bytes = account.data.get(64..72).and_then(|b| b.try_into().ok());
    bytes
        .map(u64::from_le_bytes)
        .ok_or_else(|| ChainError::Data("token account".into()))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    fn record() -> Vec<u8> {
        let mut data = discriminator("account:FillRecord").to_vec();
        data.extend([1; 32]);
        data.extend([2; 20]);
        data.extend([3; 32]);
        data.extend([4; 32]);
        data.extend(500u64.to_le_bytes());
        data.extend([5; 32]);
        data.extend(1_750_000_000i64.to_le_bytes());
        data
    }

    #[test]
    fn parses_every_record_field() {
        let address = Pubkey::new_from_array([9; 32]);
        let fill = parse_record(&record(), address).unwrap();
        assert_eq!(fill.intent_id, B256::repeat_byte(1));
        assert_eq!(fill.solver, Address::repeat_byte(2));
        assert_eq!(fill.output_token, B256::repeat_byte(4));
        assert_eq!(fill.output_amount, 500);
        assert_eq!(fill.recipient, B256::repeat_byte(5));
        assert_eq!(fill.timestamp, 1_750_000_000);
        assert_eq!(fill.tx_ref, B256::repeat_byte(9));
    }

    #[test]
    fn rejects_other_account_types_and_short_data() {
        let address = Pubkey::new_from_array([9; 32]);
        let mut other = record();
        other[0] ^= 1;
        assert!(parse_record(&other, address).is_err());
        assert!(parse_record(&record()[..RECORD_LEN - 1], address).is_err());
        let mut negative = record();
        negative[164..].copy_from_slice(&(-1i64).to_le_bytes());
        assert!(parse_record(&negative, address).is_err());
    }
}
