//! Command-line options shared by the services. Keys come from the environment only, so they never
//! show up in a process list.

use std::collections::BTreeMap;

use alloy::signers::local::PrivateKeySigner;
use hm_types::domains;

use crate::solana::{SolanaReader, SolanaRpc};
use crate::sui::SuiReader;
use crate::{ChainError, Destination, Result};

/// Reads a secp256k1 key from the environment variable `name`.
pub fn key_from_env(name: &str) -> Result<PrivateKeySigner> {
    std::env::var(name)
        .ok()
        .and_then(|value| value.trim().parse().ok())
        .ok_or_else(|| ChainError::Config(format!("{name} is missing or not a private key")))
}

/// Where the destination chains are. A chain without a fill program is not used.
#[derive(Debug, Clone, clap::Args)]
pub struct DestinationArgs {
    /// Solana JSON-RPC URL.
    #[arg(
        long,
        env = "SOLANA_RPC_URL",
        default_value = "http://127.0.0.1:18899",
        hide_env_values = true
    )]
    pub solana_rpc: String,
    /// `intent_filler` program id.
    #[arg(long, env = "SOLANA_FILLER_PROGRAM")]
    pub solana_program: Option<String>,
    /// HyperMesh domain id of that cluster.
    #[arg(long, env = "SOLANA_DOMAIN", default_value_t = domains::SOLANA_LOCALNET)]
    pub solana_domain: u64,
    /// Sui gRPC URL.
    #[arg(
        long,
        env = "SUI_RPC_URL",
        default_value = "http://127.0.0.1:19000",
        hide_env_values = true
    )]
    pub sui_rpc: String,
    /// `hypermesh` package id.
    #[arg(long, env = "SUI_PACKAGE", requires = "sui_filler")]
    pub sui_package: Option<String>,
    /// Shared `Filler` object.
    #[arg(long, env = "SUI_FILLER", requires = "sui_package")]
    pub sui_filler: Option<String>,
    /// HyperMesh domain id of that network.
    #[arg(long, env = "SUI_DOMAIN", default_value_t = domains::SUI_LOCALNET)]
    pub sui_domain: u64,
}

fn parse<T: std::str::FromStr>(value: &str, what: &str) -> Result<T> {
    value
        .parse()
        .map_err(|_| ChainError::Config(format!("invalid {what}: {value}")))
}

impl DestinationArgs {
    /// Solana reader, if a program is configured.
    pub fn solana(&self) -> Result<Option<SolanaReader>> {
        self.solana_program
            .as_deref()
            .map(|program| {
                Ok(SolanaReader {
                    rpc: SolanaRpc::new(&self.solana_rpc),
                    program: parse(program, "Solana program")?,
                })
            })
            .transpose()
    }

    /// Sui reader, if a package is configured.
    pub fn sui(&self) -> Result<Option<SuiReader>> {
        match (&self.sui_package, &self.sui_filler) {
            (Some(package), Some(filler)) => SuiReader::new(
                &self.sui_rpc,
                parse(package, "Sui package")?,
                parse(filler, "Sui filler")?,
            )
            .map(Some),
            _ => Ok(None),
        }
    }

    /// Every configured destination by domain id.
    pub fn readers(&self) -> Result<BTreeMap<u64, Destination>> {
        let mut readers = BTreeMap::new();
        if let Some(reader) = self.solana()? {
            readers.insert(self.solana_domain, Destination::Solana(reader));
        }
        if let Some(reader) = self.sui()? {
            readers.insert(self.sui_domain, Destination::Sui(reader));
        }
        if readers.is_empty() {
            return Err(ChainError::Config("no destination configured".into()));
        }
        Ok(readers)
    }
}
