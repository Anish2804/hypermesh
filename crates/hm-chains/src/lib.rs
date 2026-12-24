//! `hm-chains`: clients for the origin escrow (EVM) and the destination fill programs.
//!
//! [`Destination::observe`] is what attesters rely on. It returns a fill only once the destination
//! chain considers it final, and only from a record written by the configured fill program.
#![deny(clippy::float_arithmetic)]

pub mod cli;
pub mod evm;
pub mod solana;
pub mod sui;

use alloy::primitives::{Address, B256};
use alloy::signers::SignerSync;
use alloy::signers::local::PrivateKeySigner;
use hm_types::{ObservedFill, fill_auth_digest};

/// Errors of every client in this crate.
#[derive(Debug, thiserror::Error)]
pub enum ChainError {
    /// The node couldn't be reached or returned an error.
    #[error("rpc: {0}")]
    Rpc(String),
    /// The chain rejected the transaction.
    #[error("rejected: {0}")]
    Rejected(String),
    /// The node returned data that doesn't have the expected shape.
    #[error("unexpected data: {0}")]
    Data(String),
    /// Invalid configuration, such as an unknown token.
    #[error("config: {0}")]
    Config(String),
}

/// Result alias of this crate.
pub type Result<T> = std::result::Result<T, ChainError>;

/// What a solver wants to deliver.
#[derive(Debug, Clone, Copy)]
pub struct FillRequest {
    /// Intent being filled.
    pub intent_id: B256,
    /// Token to deliver, as named by the order.
    pub output_token: B256,
    /// Amount in base units.
    pub amount: u64,
    /// Destination account to pay.
    pub recipient: B256,
}

/// A destination chain, read-only.
#[derive(Debug, Clone)]
pub enum Destination {
    /// Solana cluster with the `intent_filler` program.
    Solana(solana::SolanaReader),
    /// Sui network with the `intent_filler` module.
    Sui(sui::SuiReader),
}

impl Destination {
    /// The final fill of `intent_id` by `solver`, if there is one.
    pub async fn observe(&self, intent_id: B256, solver: Address) -> Result<Option<ObservedFill>> {
        match self {
            Self::Solana(c) => c.observe(intent_id, solver).await,
            Self::Sui(c) => c.observe(intent_id, solver).await,
        }
    }
}

/// A destination chain with a funded account that can fill.
#[derive(Debug)]
pub enum Filler {
    /// Fills on Solana.
    Solana(solana::SolanaFiller),
    /// Fills on Sui.
    Sui(sui::SuiFiller),
}

impl Filler {
    /// Delivers the output and records it under the address of `solver`.
    pub async fn fill(&self, request: &FillRequest, solver: &PrivateKeySigner) -> Result<()> {
        match self {
            Self::Solana(c) => c.fill(request, solver).await,
            Self::Sui(c) => c.fill(request, solver).await,
        }
    }

    /// Whether a fill by `solver` exists, final or not. Used to resume after a crash.
    pub async fn already_filled(&self, intent_id: B256, solver: Address) -> Result<bool> {
        match self {
            Self::Solana(c) => c.already_filled(intent_id, solver).await,
            Self::Sui(c) => c.already_filled(intent_id, solver).await,
        }
    }

    /// Whether this account can deliver `token` at all.
    pub fn supports(&self, token: B256) -> bool {
        match self {
            Self::Solana(c) => c.mint == token,
            Self::Sui(c) => c.coin(token).is_some(),
        }
    }
}

/// Signature that lets `filler` fill `intent_id` in the name of `solver`.
fn authorize(
    solver: &PrivateKeySigner,
    fill_program: B256,
    intent_id: B256,
    filler: B256,
) -> Result<[u8; 65]> {
    solver
        .sign_hash_sync(&fill_auth_digest(fill_program, intent_id, filler))
        .map(|signature| signature.as_bytes())
        .map_err(|e| ChainError::Config(format!("solver key: {e}")))
}
