use anchor_lang::prelude::*;

/// Maximum committee size. Each signature costs a 25,000 CU `secp256k1_recover`, and a legacy
/// transaction fits about 5 signatures alongside the settle accounts (docs/specs/solana-escrow.md).
pub const MAX_SIGNERS: usize = 16;
/// Upper bound on `fill_deadline - now` at open (matches the EVM escrow).
pub const MAX_FILL_WINDOW: i64 = 7 * 24 * 60 * 60;
pub const MIN_GRACE: i64 = 10 * 60;
pub const MAX_GRACE: i64 = 7 * 24 * 60 * 60;
pub const MIN_ROTATION_DELAY: i64 = 60 * 60;
pub const MAX_ROTATION_DELAY: i64 = 30 * 24 * 60 * 60;

pub const CONFIG_SEED: &[u8] = b"config";
pub const AUTHORITY_SEED: &[u8] = b"authority";
pub const MINT_SEED: &[u8] = b"mint";
pub const VAULT_SEED: &[u8] = b"vault";
pub const DOMAIN_SEED: &[u8] = b"domain";
pub const INTENT_SEED: &[u8] = b"intent";

/// Serialized size of [`Order::encode`].
pub const ORDER_LEN: usize = 32 + 32 + 8 + 8 + 32 + 8 + 32 + 32 + 8 + 8 + 8;

/// A user's cross-chain order. Field-for-field the EVM `Order` (docs/specs/intent-lifecycle.md),
/// with Solana-native types for origin-side fields (pubkeys, i64 unix seconds).
#[derive(AnchorSerialize, AnchorDeserialize, InitSpace, Clone, Copy, PartialEq, Eq, Debug)]
pub struct Order {
    pub user: Pubkey,
    pub input_mint: Pubkey,
    pub input_amount: u64,
    pub destination_domain: u64,
    pub output_token: [u8; 32],
    pub min_output_amount: u64,
    pub recipient: [u8; 32],
    /// `Pubkey::default()` = any registered solver.
    pub exclusive_solver: Pubkey,
    pub nonce: u64,
    pub open_deadline: i64,
    pub fill_deadline: i64,
}

impl Order {
    /// Canonical byte encoding used in the intent id (fixed width, little-endian integers).
    pub fn encode(&self) -> [u8; ORDER_LEN] {
        let mut out = [0u8; ORDER_LEN];
        let mut w = Writer {
            buf: &mut out,
            pos: 0,
        };
        w.put(self.user.as_ref());
        w.put(self.input_mint.as_ref());
        w.put(&self.input_amount.to_le_bytes());
        w.put(&self.destination_domain.to_le_bytes());
        w.put(&self.output_token);
        w.put(&self.min_output_amount.to_le_bytes());
        w.put(&self.recipient);
        w.put(self.exclusive_solver.as_ref());
        w.put(&self.nonce.to_le_bytes());
        w.put(&self.open_deadline.to_le_bytes());
        w.put(&self.fill_deadline.to_le_bytes());
        debug_assert_eq!(w.pos, ORDER_LEN);
        out
    }
}

/// A destination-chain fill as observed by attesters (same fields as the EVM `Fill`).
#[derive(AnchorSerialize, AnchorDeserialize, Clone, Copy, PartialEq, Eq, Debug)]
pub struct Fill {
    pub intent_id: [u8; 32],
    /// The origin escrow (this program's id).
    pub escrow: Pubkey,
    pub destination_domain: u64,
    pub destination_tx_ref: [u8; 32],
    pub output_token: [u8; 32],
    pub output_amount: u64,
    pub recipient: [u8; 32],
    pub solver: Pubkey,
    pub fill_timestamp: u64,
}

pub(crate) struct Writer<'a> {
    pub buf: &'a mut [u8],
    pub pos: usize,
}

impl Writer<'_> {
    pub fn put(&mut self, bytes: &[u8]) {
        self.buf[self.pos..self.pos + bytes.len()].copy_from_slice(bytes);
        self.pos += bytes.len();
    }
}

#[derive(AnchorSerialize, AnchorDeserialize, InitSpace, Clone, Copy, PartialEq, Eq, Debug)]
pub enum IntentStatus {
    Open,
    Claimed,
    Settled,
    Refunded,
    Cancelled,
}

#[account]
#[derive(InitSpace)]
pub struct EscrowConfig {
    pub admin: Pubkey,
    pub pending_admin: Pubkey,
    pub paused: bool,
    /// HyperMesh domain id of this chain (docs/specs/domains.md), bound into intent ids and attestations.
    pub origin_domain: u64,
    pub settlement_grace: i64,
    pub rotation_delay: i64,
    /// Incremented on every committee change (starts at 1).
    pub epoch: u64,
    pub threshold: u8,
    pub committee_len: u8,
    /// Ethereum-style addresses (keccak(pubkey)[12..]) of the secp256k1 attester keys, ascending.
    pub committee: [[u8; 20]; MAX_SIGNERS],
    pub pending_threshold: u8,
    pub pending_len: u8,
    pub pending_committee: [[u8; 20]; MAX_SIGNERS],
    /// 0 = no pending proposal.
    pub pending_eta: i64,
    pub bump: u8,
    pub authority_bump: u8,
}

impl EscrowConfig {
    pub fn committee(&self) -> &[[u8; 20]] {
        &self.committee[..self.committee_len as usize]
    }
}

#[account]
#[derive(InitSpace)]
pub struct MintConfig {
    pub mint: Pubkey,
    pub enabled: bool,
    /// Sum of `input_amount` over Open and Claimed intents for this mint (INV-1).
    pub escrowed: u64,
    pub bump: u8,
    pub vault_bump: u8,
}

#[account]
#[derive(InitSpace)]
pub struct DomainConfig {
    pub domain: u64,
    pub supported: bool,
    pub bump: u8,
}

#[account]
#[derive(InitSpace)]
pub struct Intent {
    pub intent_id: [u8; 32],
    pub order: Order,
    pub status: IntentStatus,
    /// Claiming solver (default until claimed).
    pub solver: Pubkey,
    pub bump: u8,
}
