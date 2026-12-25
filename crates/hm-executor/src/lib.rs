//! `hm-executor`: signs and sends the searcher's own transactions, on test networks only.
//!
//! A [`Bundle`] can't hold anyone else's transaction (ADR-0002). Without a foreign transaction in it
//! there is nothing to run in front of or to sandwich, whatever the strategy does.
#![deny(clippy::float_arithmetic)]

use alloy::consensus::transaction::SignerRecoverable;
use alloy::consensus::{Transaction, TxEnvelope};
use alloy::eips::eip2718::{Decodable2718, Encodable2718};
use alloy::network::{EthereumWallet, NetworkTransactionBuilder, TransactionBuilder};
use alloy::primitives::{Address, Bytes, TxHash, U256};
use alloy::providers::{DynProvider, Provider};
use alloy::rpc::types::{TransactionReceipt, TransactionRequest};
use alloy::signers::local::PrivateKeySigner;
use alloy::sol_types::SolCall;
use hm_chains::evm::ALLOWED_CHAIN_IDS;

/// `FlashArbRouter`, only what the searcher uses.
pub mod abi {
    alloy::sol! {
        #[derive(Debug, Default)]
        struct Hop {
            uint8 venue;
            address pool;
            address tokenOut;
            uint24 fee;
            int24 tickSpacing;
            address hooks;
            bool nativeEth;
        }
        function arbitrage(address token, uint256 amount, Hop[] hops, uint256 minProfit, uint256 deadline) returns (uint256 profit);
        event Executed(address indexed token, uint256 borrowed, uint256 profit);
    }
}

/// Errors of the executor.
#[derive(Debug, thiserror::Error)]
pub enum ExecutorError {
    /// Not a chain this project may sign for (ADR-0001).
    #[error("chain {0} is not a test network; refusing to sign")]
    Chain(u64),
    /// A transaction of someone else in a bundle (ADR-0002).
    #[error("a bundle may only hold our own transactions, not one of {0}")]
    Foreign(Address),
    /// A transaction in a bundle that can't be read, or for another chain.
    #[error("invalid transaction in a bundle: {0}")]
    Invalid(String),
    /// The node failed or refused.
    #[error("EVM node: {0}")]
    Rpc(String),
}

fn rpc(error: impl std::fmt::Display) -> ExecutorError {
    ExecutorError::Rpc(error.to_string())
}

/// Fails for every chain outside the allowlist (ADR-0001).
pub fn check_chain(chain_id: u64) -> Result<(), ExecutorError> {
    if ALLOWED_CHAIN_IDS.contains(&chain_id) {
        Ok(())
    } else {
        Err(ExecutorError::Chain(chain_id))
    }
}

/// Signed transactions of one searcher, in order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Bundle(Vec<Bytes>);

impl Bundle {
    /// Accepts signed transactions only if `owner` sent all of them on `chain_id`.
    pub fn new(raw: Vec<Bytes>, owner: Address, chain_id: u64) -> Result<Self, ExecutorError> {
        check_chain(chain_id)?;
        for bytes in &raw {
            let invalid = |what: String| ExecutorError::Invalid(what);
            let tx = TxEnvelope::decode_2718_exact(bytes).map_err(|e| invalid(e.to_string()))?;
            let sender = tx.recover_signer().map_err(|e| invalid(e.to_string()))?;
            if sender != owner {
                return Err(ExecutorError::Foreign(sender));
            }
            if tx.chain_id() != Some(chain_id) {
                return Err(invalid(format!("chain {:?}", tx.chain_id())));
            }
        }
        Ok(Self(raw))
    }

    /// The signed transactions.
    pub fn transactions(&self) -> &[Bytes] {
        &self.0
    }
}

/// Fees of a transaction.
#[derive(Debug, Clone, Copy)]
pub struct Gas {
    /// Gas limit.
    pub limit: u64,
    /// Most to pay per gas, in wei.
    pub max_fee: u128,
    /// Tip per gas, in wei.
    pub tip: u128,
}

/// Holds the key and the next nonce.
#[derive(Debug, Clone)]
pub struct Executor {
    provider: DynProvider,
    wallet: EthereumWallet,
    /// Address of the key.
    pub owner: Address,
    /// Chain it signs for.
    pub chain_id: u64,
    nonce: u64,
}

impl Executor {
    /// Checks the chain before it accepts the key.
    pub async fn new(provider: DynProvider, key: PrivateKeySigner) -> Result<Self, ExecutorError> {
        let chain_id = provider.get_chain_id().await.map_err(rpc)?;
        check_chain(chain_id)?;
        let owner = key.address();
        let nonce = provider.get_transaction_count(owner).await.map_err(rpc)?;
        Ok(Self {
            provider,
            wallet: EthereumWallet::from(key),
            owner,
            chain_id,
            nonce,
        })
    }

    /// Signs one call as a bundle. `to` is empty for a deployment.
    pub async fn bundle(
        &self,
        to: Option<Address>,
        input: Bytes,
        gas: Gas,
    ) -> Result<Bundle, ExecutorError> {
        let mut tx = TransactionRequest::default()
            .with_chain_id(self.chain_id)
            .with_nonce(self.nonce)
            .with_value(U256::ZERO)
            .with_gas_limit(gas.limit)
            .with_max_fee_per_gas(gas.max_fee)
            .with_max_priority_fee_per_gas(gas.tip);
        tx = match to {
            Some(to) => tx.with_to(to).with_input(input),
            None => tx.with_deploy_code(input),
        };
        let signed = tx.build(&self.wallet).await.map_err(rpc)?;
        Bundle::new(
            vec![signed.encoded_2718().into()],
            self.owner,
            self.chain_id,
        )
    }

    /// Sends a bundle to the public mempool, transaction by transaction.
    pub async fn send(&mut self, bundle: &Bundle) -> Result<Vec<TxHash>, ExecutorError> {
        let mut hashes = vec![];
        for raw in bundle.transactions() {
            let pending = self.provider.send_raw_transaction(raw).await.map_err(rpc)?;
            self.nonce += 1;
            hashes.push(*pending.tx_hash());
        }
        Ok(hashes)
    }

    /// Receipt, once the transaction is in a block.
    pub async fn receipt(&self, hash: TxHash) -> Result<Option<TransactionReceipt>, ExecutorError> {
        self.provider
            .get_transaction_receipt(hash)
            .await
            .map_err(rpc)
    }

    /// Reads the nonce again, after a transaction was lost or a reorg.
    pub async fn resync(&mut self) -> Result<(), ExecutorError> {
        self.nonce = self
            .provider
            .get_transaction_count(self.owner)
            .await
            .map_err(rpc)?;
        Ok(())
    }
}

/// Call data of an arbitrage.
pub fn arbitrage_call(
    token: Address,
    amount: U256,
    hops: Vec<abi::Hop>,
    min_profit: U256,
    deadline: u64,
) -> Bytes {
    abi::arbitrageCall {
        token,
        amount,
        hops,
        minProfit: min_profit,
        deadline: U256::from(deadline),
    }
    .abi_encode()
    .into()
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use alloy::network::EthereumWallet;

    use super::*;

    const POOL: Address = Address::repeat_byte(7);

    async fn swap(key: &PrivateKeySigner, chain_id: u64, nonce: u64) -> Bytes {
        TransactionRequest::default()
            .with_chain_id(chain_id)
            .with_nonce(nonce)
            .with_to(POOL)
            .with_gas_limit(100_000)
            .with_max_fee_per_gas(1)
            .with_max_priority_fee_per_gas(0)
            .build(&EthereumWallet::from(key.clone()))
            .await
            .unwrap()
            .encoded_2718()
            .into()
    }

    /// ADR-0002: every bundle with a user's transaction on the pool is refused, in any order.
    #[tokio::test]
    async fn bundles_cannot_hold_a_users_transaction() {
        let (us, user) = (PrivateKeySigner::random(), PrivateKeySigner::random());
        let (ours, ours_too) = (swap(&us, 31337, 0).await, swap(&us, 31337, 1).await);
        let theirs = swap(&user, 31337, 0).await;
        let sandwich = vec![ours.clone(), theirs.clone(), ours_too.clone()];
        let front_run = vec![ours.clone(), theirs.clone()];
        let back_run = vec![theirs, ours.clone()];
        for raw in [sandwich, front_run, back_run] {
            let refused = Bundle::new(raw, us.address(), 31337);
            assert!(matches!(refused, Err(ExecutorError::Foreign(a)) if a == user.address()));
        }
        assert!(Bundle::new(vec![ours, ours_too], us.address(), 31337).is_ok());
    }

    /// ADR-0001.
    #[tokio::test]
    async fn only_test_networks_are_signed_for() {
        for chain in [31337, 11_155_111] {
            assert!(check_chain(chain).is_ok());
        }
        for chain in [0, 1, 10, 56, 137, 8453, 42161] {
            assert!(matches!(check_chain(chain), Err(ExecutorError::Chain(c)) if c == chain));
        }
        let us = PrivateKeySigner::random();
        let mainnet = swap(&us, 1, 0).await;
        assert!(Bundle::new(vec![mainnet.clone()], us.address(), 1).is_err());
        assert!(Bundle::new(vec![mainnet], us.address(), 31337).is_err());
        assert!(Bundle::new(vec![Bytes::from_static(&[2, 1])], us.address(), 31337).is_err());
    }
}
