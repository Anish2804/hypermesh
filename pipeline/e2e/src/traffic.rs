//! Real escrow transactions on a chain that mines only when told to.

use alloy::primitives::{B256, Bytes, U256, keccak256};
use alloy::providers::{DynProvider, ext::AnvilApi};
use alloy::signers::SignerSync;
use alloy::signers::local::PrivateKeySigner;
use hm_chains::ChainError;
use hm_chains::evm::{Escrow, submit};
use hm_e2e::Res;
use hm_e2e::deploy::Origin;
use hm_types::{Fill, Order};

/// Input of every intent, in base units.
const INPUT: u64 = 1_000;
const DAY: u64 = 86_400;

/// Sends transactions as one user and one solver.
pub struct Traffic {
    pub origin: Origin,
    pub user: Escrow,
    pub solver: Escrow,
    pub solver_key: PrivateKeySigner,
    pub committee: Vec<PrivateKeySigner>,
    pub domain: u64,
    /// Sent orders that may still be open, and claimed ones.
    pub open: Vec<Order>,
    pub claimed: Vec<Order>,
    pub nonce: u64,
    /// Transactions sent.
    pub sent: u64,
}

impl Traffic {
    pub fn provider(&self) -> &DynProvider {
        self.origin.escrow.contract.provider()
    }

    pub async fn mine(&self) -> Res<()> {
        self.provider().evm_mine(None).await?;
        Ok(())
    }

    fn accept<T>(&mut self, result: hm_chains::Result<T>) -> Res<bool> {
        match result {
            Ok(_) => {
                self.sent += 1;
                Ok(true)
            }
            // The intent was opened or claimed on a fork that is gone.
            Err(ChainError::Rejected(_)) => Ok(false),
            Err(error) => Err(error.into()),
        }
    }

    pub async fn open(&mut self) -> Res<()> {
        let deadline = self.origin.escrow.head().await?.1 + DAY;
        self.nonce += 1;
        let order = Order {
            user: self.user_address(),
            inputToken: self.origin.token,
            inputAmount: U256::from(INPUT),
            destinationDomain: self.domain,
            outputToken: B256::repeat_byte(7),
            minOutputAmount: INPUT / 2,
            recipient: keccak256(self.nonce.to_be_bytes()),
            exclusiveSolver: alloy::primitives::Address::ZERO,
            nonce: U256::from(self.nonce),
            openDeadline: deadline,
            fillDeadline: deadline,
        };
        let call = self.user.contract.open(order.clone(), Bytes::new());
        let sent = submit(call).await;
        if self.accept(sent)? {
            self.open.push(order);
        }
        Ok(())
    }

    fn user_address(&self) -> alloy::primitives::Address {
        hm_e2e::deploy::anvil_key(USER).map_or_else(|_| Default::default(), |k| k.address())
    }

    /// Moves older intents on: cancels some, claims most, and settles claimed ones.
    pub async fn advance(&mut self) -> Res<()> {
        if self.claimed.len() > 1 {
            let order = self.claimed.remove(0);
            let fill = Fill {
                intentId: self.origin.escrow.origin.intent_id(&order),
                escrow: self.origin.escrow.origin.escrow,
                destinationDomain: order.destinationDomain,
                destinationTxRef: keccak256(order.recipient),
                outputToken: order.outputToken,
                outputAmount: order.minOutputAmount,
                recipient: order.recipient,
                solver: self.solver_key.address(),
                fillTimestamp: order.fillDeadline,
            };
            let digest = self.origin.escrow.origin.fill_digest(&fill);
            let mut keys: Vec<_> = self.committee.iter().take(2).collect();
            keys.sort_by_key(|k| k.address());
            let mut signatures = Vec::new();
            for key in keys {
                signatures.push(key.sign_hash_sync(&digest)?.as_bytes().to_vec().into());
            }
            let sent = self.solver.submit_fill(&order, &fill, signatures).await;
            self.accept(sent)?;
        }
        if self.open.len() > 2 {
            let order = self.open.remove(0);
            if self.sent.is_multiple_of(5) {
                let sent = submit(self.user.contract.cancel(order)).await;
                self.accept(sent)?;
            } else {
                let sent = submit(self.solver.contract.claim(order.clone())).await;
                if self.accept(sent)? {
                    self.claimed.push(order);
                }
            }
        }
        Ok(())
    }

    /// One block with a few transactions.
    pub async fn block(&mut self) -> Res<()> {
        self.open().await?;
        self.advance().await?;
        self.mine().await
    }

    /// Replaces the last `depth` blocks by `depth + 1` other ones.
    pub async fn reorg(&mut self, depth: u64) -> Res<()> {
        self.provider().anvil_rollback(Some(depth)).await?;
        // The new fork starts with a transaction the old one didn't have.
        self.block().await?;
        for _ in 0..depth {
            if self.sent.is_multiple_of(2) {
                self.block().await?;
            } else {
                self.open().await?;
                self.mine().await?;
            }
        }
        Ok(())
    }
}

/// Anvil account of the user and of the solver.
pub const USER: usize = 5;
pub const SOLVER: usize = 6;
