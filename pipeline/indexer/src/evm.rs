//! EVM source: logs of the configured contracts, reorg-safe from the first confirmation.

use std::collections::BTreeMap;

use alloy::eips::BlockNumberOrTag;
use alloy::primitives::{Address, B256, BloomInput};
use alloy::providers::{DynProvider, Provider, ProviderBuilder};
use alloy::rpc::types::{Filter, Header, Log};
use alloy::sol_types::SolEventInterface;
use hm_chains::{ChainError, Result};
use hm_stream::link::Hash;
use hm_stream::proto;
use hm_stream::proto::event::Body;
use hm_types::IntentEscrow::IntentEscrowEvents as Escrow;

use crate::{Found, Source, Step, progress};

/// Blocks this close to the head are read one by one and by hash, so that a reorg or a lagging node
/// can't produce a mixture. Older ones are read as ranges.
const NEAR_HEAD: u64 = 32;
/// Requests at a time.
const PARALLEL: usize = 6;
/// Blocks per step near the head.
const BATCH: u64 = 24;

/// Follows contracts on one EVM chain.
#[derive(Debug, Clone)]
pub struct EvmSource {
    provider: DynProvider,
    chain: String,
    escrow: Address,
    contracts: Vec<Address>,
    start: u64,
    range: u64,
}

fn rpc(error: impl std::fmt::Display) -> ChainError {
    ChainError::Rpc(error.to_string())
}

fn missing(what: &str) -> ChainError {
    ChainError::Data(format!("log without {what}"))
}

impl EvmSource {
    /// Reads `escrow` and `others` from block `start` on. `range` is the largest `eth_getLogs`
    /// range the node allows.
    pub async fn connect(
        url: &str,
        escrow: Address,
        others: &[Address],
        start: u64,
        range: u64,
    ) -> Result<Self> {
        let url = url
            .parse()
            .map_err(|_| ChainError::Config("invalid EVM RPC URL".into()))?;
        let provider = ProviderBuilder::new().connect_http(url).erased();
        let chain_id = provider.get_chain_id().await.map_err(rpc)?;
        let mut contracts = vec![escrow];
        contracts.extend(others);
        Ok(Self {
            provider,
            chain: format!("evm-{chain_id}"),
            escrow,
            contracts,
            start,
            range: range.max(1),
        })
    }

    async fn header(&self, number: BlockNumberOrTag) -> Result<Option<Header>> {
        let block = self.provider.get_block_by_number(number).await;
        Ok(block.map_err(rpc)?.map(|b| b.header))
    }

    fn filter(&self) -> Filter {
        Filter::new().address(self.contracts.clone())
    }

    async fn logs(&self, filter: &Filter) -> Result<Vec<Log>> {
        self.provider.get_logs(filter).await.map_err(rpc)
    }

    fn event(&self, log: &Log) -> Result<proto::Event> {
        let index = log.log_index.ok_or_else(|| missing("index"))?;
        Ok(proto::Event {
            index: u32::try_from(index).map_err(|_| missing("a sane index"))?,
            tx: log
                .transaction_hash
                .ok_or_else(|| missing("transaction"))?
                .to_vec(),
            emitter: log.address().to_vec(),
            body: Some(body(log, self.escrow)),
        })
    }

    fn found(&self, header: &Header, logs: &[Log]) -> Result<Found> {
        let mut events: Vec<_> = logs.iter().map(|l| self.event(l)).collect::<Result<_>>()?;
        events.sort_by_key(|e| e.index);
        Ok(Found {
            number: header.number,
            hash: header.hash.0,
            timestamp_ms: header.timestamp.saturating_mul(1_000),
            events,
        })
    }

    /// Block `number` with its logs, if the node has it.
    async fn block(&self, number: u64) -> Result<Option<(B256, Found)>> {
        let Some(header) = self.header(number.into()).await? else {
            return Ok(None);
        };
        // The bloom filter has no false negatives, so most blocks need no second request.
        let bloom = &header.logs_bloom;
        let may_match = |c: &Address| bloom.contains_input(BloomInput::Raw(c.as_slice()));
        let logs = if self.contracts.iter().any(may_match) {
            self.logs(&self.filter().at_block_hash(header.hash)).await?
        } else {
            vec![]
        };
        Ok(Some((header.parent_hash, self.found(&header, &logs)?)))
    }

    async fn near_head(&self, tip: Option<(u64, Hash)>, from: u64, head: u64) -> Result<Step> {
        let to = head.min(from + BATCH - 1);
        let blocks = progress(PARALLEL, (from..=to).map(|number| self.block(number))).await?;
        let mut parent = tip.map(|(_, hash)| hash);
        let mut found = Vec::new();
        for block in blocks {
            let Some((parent_hash, block)) = block else {
                break;
            };
            if parent.is_some_and(|hash| hash != parent_hash.0) {
                // Between two of the new blocks: keep the ones that connect.
                if found.is_empty() {
                    return Ok(Step::Reorg);
                }
                break;
            }
            parent = Some(block.hash);
            found.push(block);
        }
        Ok(Step::Blocks(found))
    }

    async fn range(&self, tip: Option<(u64, Hash)>, from: u64, to: u64) -> Result<Step> {
        let end = self
            .header(to.into())
            .await?
            .ok_or_else(|| ChainError::Data(format!("block {to} is missing")))?;
        let logs = self
            .logs(&self.filter().from_block(from).to_block(to))
            .await?;
        if let Some((number, hash)) = tip
            && self.hash(number).await? != Some(hash)
        {
            return Ok(Step::Reorg);
        }
        // The end block was canonical before and after the logs were read, so they belong to it.
        if self.hash(to).await? != Some(end.hash.0) {
            return Ok(Step::Idle);
        }
        let mut by_block: BTreeMap<u64, Vec<Log>> = BTreeMap::new();
        for log in logs {
            let number = log.block_number.ok_or_else(|| missing("block"))?;
            by_block.entry(number).or_default().push(log);
        }
        by_block.entry(to).or_default();
        let blocks = by_block.iter().map(|(number, logs)| {
            let end = &end;
            async move {
                if *number == to {
                    return self.found(end, logs);
                }
                let hash = logs[0].block_hash.ok_or_else(|| missing("block hash"))?;
                let block = self.provider.get_block_by_hash(hash).await.map_err(rpc)?;
                let header = block.ok_or_else(|| missing("a known block"))?.header;
                self.found(&header, logs)
            }
        });
        Ok(Step::Blocks(progress(PARALLEL, blocks).await?))
    }
}

impl Source for EvmSource {
    fn chain(&self) -> &str {
        &self.chain
    }

    fn start(&self) -> u64 {
        self.start
    }

    async fn next(&self, tip: Option<(u64, Hash)>) -> Result<Step> {
        let head = self
            .header(BlockNumberOrTag::Latest)
            .await?
            .ok_or_else(|| ChainError::Data("no latest block".into()))?;
        let from = tip.map_or(self.start, |(number, _)| number + 1);
        if from > head.number {
            // A lower head is a lagging node, or a fork that will show once it is as long.
            let replaced = tip.is_some_and(|t| t.0 == head.number && t.1 != head.hash.0);
            return Ok(if replaced { Step::Reorg } else { Step::Idle });
        }
        let settled = head.number.saturating_sub(NEAR_HEAD);
        if from < settled {
            self.range(tip, from, settled.min(from + self.range - 1))
                .await
        } else {
            self.near_head(tip, from, head.number).await
        }
    }

    async fn hash(&self, number: u64) -> Result<Option<Hash>> {
        Ok(self.header(number.into()).await?.map(|h| h.hash.0))
    }
}

/// Escrow events by name, everything else as a raw log.
fn body(log: &Log, escrow: Address) -> Body {
    let raw = || {
        let data = log.data();
        Body::EvmLog(proto::EvmLog {
            topics: data.topics().iter().map(|t| t.to_vec()).collect(),
            data: data.data.to_vec(),
        })
    };
    if log.address() != escrow {
        return raw();
    }
    let Ok(event) = Escrow::decode_log(&log.inner) else {
        return raw(); // Admin events aren't part of the binding.
    };
    match event.data {
        Escrow::IntentOpened(e) => Body::IntentOpened(proto::IntentOpened {
            intent_id: e.intentId.to_vec(),
            user: e.user.to_vec(),
            input_token: e.order.inputToken.to_vec(),
            input_amount: e.order.inputAmount.to_be_bytes::<32>().to_vec(),
            destination_domain: e.order.destinationDomain,
            output_token: e.order.outputToken.to_vec(),
            min_output_amount: e.order.minOutputAmount,
            recipient: e.order.recipient.to_vec(),
            exclusive_solver: e.order.exclusiveSolver.to_vec(),
            open_deadline: e.order.openDeadline,
            fill_deadline: e.order.fillDeadline,
        }),
        Escrow::IntentClaimed(e) => Body::IntentClaimed(proto::IntentClaimed {
            intent_id: e.intentId.to_vec(),
            solver: e.solver.to_vec(),
        }),
        Escrow::IntentSettled(e) => Body::IntentSettled(proto::IntentSettled {
            intent_id: e.intentId.to_vec(),
            solver: e.solver.to_vec(),
            destination_tx_ref: e.destinationTxRef.to_vec(),
            output_amount: e.outputAmount,
        }),
        Escrow::IntentRefunded(e) => Body::IntentRefunded(proto::IntentRefunded {
            intent_id: e.intentId.to_vec(),
            user: e.user.to_vec(),
            solver_slashed: e.solverSlashed,
        }),
        Escrow::IntentCancelled(e) => Body::IntentCancelled(proto::IntentCancelled {
            intent_id: e.intentId.to_vec(),
            user: e.user.to_vec(),
        }),
        Escrow::InvalidFillReported(e) => Body::InvalidFillReported(proto::InvalidFillReported {
            intent_id: e.intentId.to_vec(),
            solver: e.solver.to_vec(),
            destination_tx_ref: e.destinationTxRef.to_vec(),
        }),
    }
}
