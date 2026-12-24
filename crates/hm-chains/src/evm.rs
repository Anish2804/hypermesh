//! Origin side: the `IntentEscrow` contract and an in-memory view of its intents.

use std::collections::BTreeMap;
use std::time::Duration;

use alloy::contract::{CallBuilder, CallDecoder};
use alloy::eips::BlockNumberOrTag;
use alloy::network::{Ethereum, EthereumWallet};
use alloy::primitives::{Address, B256, Bytes, TxHash};
use alloy::providers::{DynProvider, PendingTransactionBuilder, Provider, ProviderBuilder};
use alloy::rpc::types::{Filter, Log};
use alloy::signers::local::PrivateKeySigner;
use alloy::sol_types::SolEventInterface;
use hm_types::IntentEscrow::{IntentEscrowEvents as Event, IntentEscrowInstance};
use hm_types::{Fill, IntentEscrow, Order, Origin, Status};

use crate::{ChainError, Result};

/// Chains this project may sign for (ADR-0001): Anvil and Sepolia.
pub const ALLOWED_CHAIN_IDS: [u64; 2] = [31337, 11_155_111];
/// Free RPC tiers limit `eth_getLogs` ranges.
const LOG_RANGE: u64 = 2_000;
/// After this, a transaction counts as lost and the caller decides again from the chain state.
const RECEIPT_TIMEOUT: Duration = Duration::from_secs(90);

fn rpc(error: impl std::fmt::Display) -> ChainError {
    ChainError::Rpc(error.to_string())
}

/// Provider that signs with `key`. Refuses any chain outside [`ALLOWED_CHAIN_IDS`].
pub async fn connect(url: &str, key: PrivateKeySigner) -> Result<DynProvider> {
    let url = url
        .parse()
        .map_err(|_| ChainError::Config("invalid EVM RPC URL".into()))?;
    let provider = ProviderBuilder::new()
        .with_simple_nonce_management()
        .wallet(EthereumWallet::from(key))
        .connect_http(url)
        .erased();
    let chain_id = provider.get_chain_id().await.map_err(rpc)?;
    if !ALLOWED_CHAIN_IDS.contains(&chain_id) {
        return Err(ChainError::Config(format!(
            "chain {chain_id} is not a test network; refusing to sign"
        )));
    }
    if chain_id == 31337 {
        // The default would add a quarter second to every transaction on an instant chain.
        provider
            .client()
            .set_poll_interval(Duration::from_millis(50));
    }
    Ok(provider)
}

/// Sends a contract call and waits for a successful receipt.
pub async fn send<P: Provider, D: CallDecoder>(
    call: CallBuilder<P, D, Ethereum>,
) -> Result<TxHash> {
    confirm(submit(call).await?).await
}

/// Sends a contract call without waiting for a block. Reverts found while estimating gas are
/// reported without sending anything.
///
/// Calls of one account must be submitted one after another, because the nonce is the number of
/// transactions the node knows. Waiting for them with [`confirm`] can overlap.
pub async fn submit<P: Provider, D: CallDecoder>(
    call: CallBuilder<P, D, Ethereum>,
) -> Result<PendingTransactionBuilder<Ethereum>> {
    call.send().await.map_err(|e| match e.as_revert_data() {
        Some(data) => ChainError::Rejected(format!("revert {data}")),
        None => rpc(e),
    })
}

/// Waits for a successful receipt.
pub async fn confirm(pending: PendingTransactionBuilder<Ethereum>) -> Result<TxHash> {
    let receipt = pending
        .with_timeout(Some(RECEIPT_TIMEOUT))
        .get_receipt()
        .await
        .map_err(rpc)?;
    if !receipt.status() {
        return Err(ChainError::Rejected(format!(
            "{} reverted",
            receipt.transaction_hash
        )));
    }
    Ok(receipt.transaction_hash)
}

/// Client for one escrow deployment.
#[derive(Debug, Clone)]
pub struct Escrow {
    /// Contract handle.
    pub contract: IntentEscrowInstance<DynProvider>,
    /// Chain and addresses that orders and attestations are bound to.
    pub origin: Origin,
    /// Seconds after the fill deadline during which a claimed intent can still settle.
    pub grace: u64,
}

impl Escrow {
    /// Reads the immutable configuration of the escrow at `address`.
    pub async fn load(provider: DynProvider, address: Address) -> Result<Self> {
        let chain_id = provider.get_chain_id().await.map_err(rpc)?;
        let contract = IntentEscrow::new(address, provider);
        let verifier = contract.verifier().call().await.map_err(rpc)?;
        let grace = contract.settlementGrace().call().await.map_err(rpc)?;
        Ok(Self {
            contract,
            origin: Origin {
                chain_id,
                escrow: address,
                verifier,
            },
            grace,
        })
    }

    /// Latest block's number and timestamp.
    pub async fn head(&self) -> Result<(u64, u64)> {
        let block = self
            .contract
            .provider()
            .get_block_by_number(BlockNumberOrTag::Latest)
            .await
            .map_err(rpc)?
            .ok_or_else(|| ChainError::Data("no latest block".into()))?;
        Ok((block.header.number, block.header.timestamp))
    }

    /// Status and solver at the latest block.
    pub async fn state(&self, intent_id: B256) -> Result<(Status, Address)> {
        let state = self
            .contract
            .intentState(intent_id)
            .call()
            .await
            .map_err(rpc)?;
        Ok((state.status, state.solver))
    }

    /// Submits `settle` when the terms are satisfied, `reportInvalidFill` otherwise.
    pub async fn submit_fill(
        &self,
        order: &Order,
        fill: &Fill,
        signatures: Vec<Bytes>,
    ) -> Result<PendingTransactionBuilder<Ethereum>> {
        let (order, fill) = (order.clone(), fill.clone());
        if hm_types::terms_satisfied(&order, &fill) {
            submit(self.contract.settle(order, fill, signatures)).await
        } else {
            submit(self.contract.reportInvalidFill(order, fill, signatures)).await
        }
    }

    async fn block_hash(&self, number: u64) -> Result<Option<B256>> {
        let block = self
            .contract
            .provider()
            .get_block_by_number(number.into())
            .await
            .map_err(rpc)?;
        Ok(block.map(|b| b.header.hash))
    }
}

/// One intent as seen in the escrow's events.
#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Intent {
    /// The full order, needed for every escrow call.
    pub order: Order,
    /// Current status.
    pub status: Status,
    /// Claiming solver, if any.
    pub solver: Option<Address>,
    /// Whether a bond was slashed.
    pub slashed: bool,
    /// Delivered amount, once settled.
    pub output_amount: Option<u64>,
    /// Destination reference of the attested fill.
    pub destination_tx_ref: Option<B256>,
    /// Transaction that opened the intent.
    pub open_tx: Option<TxHash>,
    /// Transaction of the last transition.
    pub last_tx: Option<TxHash>,
}

/// All intents of an escrow, rebuilt from events. There is no other state to lose: after a crash
/// or a reorg it is read again from the chain.
#[derive(Debug)]
pub struct IntentBook {
    /// By intent id.
    pub intents: BTreeMap<B256, Intent>,
    deploy_block: u64,
    confirmations: u64,
    synced: Option<(u64, B256)>,
}

impl IntentBook {
    /// `confirmations` blocks behind the head are treated as stable.
    pub fn new(deploy_block: u64, confirmations: u64) -> Self {
        Self {
            intents: BTreeMap::new(),
            deploy_block,
            confirmations,
            synced: None,
        }
    }

    /// Applies new events. Starts over if the last block seen is no longer canonical.
    pub async fn sync(&mut self, escrow: &Escrow) -> Result<()> {
        if let Some((number, hash)) = self.synced
            && escrow.block_hash(number).await? != Some(hash)
        {
            tracing::warn!(number, "origin reorg, rebuilding");
            self.synced = None;
        }
        if self.synced.is_none() {
            self.intents.clear();
        }
        let target = escrow.head().await?.0.saturating_sub(self.confirmations);
        let mut from = self.synced.map_or(self.deploy_block, |(n, _)| n + 1);
        while from <= target {
            let to = target.min(from + LOG_RANGE - 1);
            // Hash before logs: if a reorg lands in between, the next sync sees a stale hash.
            let hash = escrow
                .block_hash(to)
                .await?
                .ok_or_else(|| ChainError::Data(format!("block {to} is missing")))?;
            let filter = Filter::new()
                .address(escrow.origin.escrow)
                .from_block(from)
                .to_block(to);
            let logs = escrow
                .contract
                .provider()
                .get_logs(&filter)
                .await
                .map_err(rpc)?;
            for log in &logs {
                self.apply(log);
            }
            self.synced = Some((to, hash));
            from = to + 1;
        }
        Ok(())
    }

    fn apply(&mut self, log: &Log) {
        // Admin events of the escrow aren't part of the binding.
        let Ok(event) = Event::decode_log(&log.inner) else {
            return;
        };
        let tx = log.transaction_hash;
        if let Event::IntentOpened(e) = &event.data {
            let intent = Intent {
                order: e.order.clone(),
                status: Status::Open,
                solver: None,
                slashed: false,
                output_amount: None,
                destination_tx_ref: None,
                open_tx: tx,
                last_tx: tx,
            };
            self.intents.insert(e.intentId, intent);
            return;
        }
        let id = match &event.data {
            Event::IntentOpened(e) => e.intentId,
            Event::IntentClaimed(e) => e.intentId,
            Event::IntentSettled(e) => e.intentId,
            Event::IntentRefunded(e) => e.intentId,
            Event::IntentCancelled(e) => e.intentId,
            Event::InvalidFillReported(e) => e.intentId,
        };
        let Some(intent) = self.intents.get_mut(&id) else {
            return;
        };
        intent.last_tx = tx;
        match event.data {
            Event::IntentOpened(_) => {}
            Event::IntentClaimed(e) => {
                intent.status = Status::Claimed;
                intent.solver = Some(e.solver);
            }
            Event::IntentSettled(e) => {
                intent.status = Status::Settled;
                intent.output_amount = Some(e.outputAmount);
                intent.destination_tx_ref = Some(e.destinationTxRef);
            }
            Event::IntentRefunded(e) => {
                intent.status = Status::Refunded;
                intent.slashed = e.solverSlashed;
            }
            Event::IntentCancelled(_) => intent.status = Status::Cancelled,
            Event::InvalidFillReported(e) => intent.destination_tx_ref = Some(e.destinationTxRef),
        }
    }
}
