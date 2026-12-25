//! `hm-searcher`: watches the pools of one token pair, and takes price gaps that finished blocks
//! have left behind, on test networks only (ADR-0001, ADR-0002).
//!
//! For every new block: read its pool logs, update the market, look for a trade, run it in revm on
//! the state of that block, ask the risk module, send it. It never sees pending transactions.
#![deny(clippy::float_arithmetic)]

use std::collections::BTreeSet;
use std::time::{Duration, Instant};

use alloy::consensus::BlockHeader;
use alloy::eips::BlockId;
use alloy::eips::eip1559::BaseFeeParams;
use alloy::primitives::{Address, B256, TxHash, U256};
use alloy::providers::{DynProvider, Provider};
use alloy::rpc::types::{Filter, Header};
use alloy::sol_types::{SolCall, SolEvent};
use hm_chains::ChainError;
use hm_evm_sim::vm::{SimError, Vm};
use hm_executor::{Executor, ExecutorError, Gas, abi, arbitrage_call};
use hm_ingest::Loader;
use hm_normalizer::{NormalizeError, from_log};
use hm_risk::{Proposal, Refusal, Risk};
use hm_strategies::arbitrage::{Opportunity, Search};
use hm_strategies::market::{Applied, Market, State};
use serde_json::value::RawValue;

/// Tip per gas. Test networks have no competition to outbid.
const TIP: u128 = 1_000_000_000;
/// Blocks to wait for a sent trade before it counts as lost.
const PATIENCE: u64 = 5;

/// Errors of the searcher.
#[derive(Debug, thiserror::Error)]
pub enum SearcherError {
    /// The node failed.
    #[error(transparent)]
    Chain(#[from] ChainError),
    /// Sending failed.
    #[error(transparent)]
    Executor(#[from] ExecutorError),
    /// The simulation couldn't run.
    #[error(transparent)]
    Sim(#[from] SimError),
    /// The node sent a malformed log.
    #[error(transparent)]
    Log(#[from] NormalizeError),
}

/// Result alias of this crate.
pub type Result<T> = std::result::Result<T, SearcherError>;

fn rpc(error: impl std::fmt::Display) -> SearcherError {
    ChainError::Rpc(error.to_string()).into()
}

/// Uniswap version of a pool.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Version {
    /// Constant product pair.
    V2,
    /// Concentrated liquidity.
    V3,
}

/// Pools and tokens to trade.
#[derive(Debug, Clone)]
pub struct Pair {
    /// Token with the lower address.
    pub token0: Address,
    /// The other token.
    pub token1: Address,
    /// Wrapped ether, which must be the token that is not the profit token. Prices the gas.
    pub weth: Address,
    /// All pools.
    pub pools: Vec<(Address, Version)>,
}

/// What to trade, and through which router.
#[derive(Debug, Clone)]
pub struct Target {
    /// Pools and tokens.
    pub pair: Pair,
    /// `FlashArbRouter` that the executor's key owns.
    pub router: Address,
    /// Trade sizes.
    pub search: Search,
}

/// Time spent on one block, measured from the arrival of its header.
#[derive(Debug, Clone, Copy, Default)]
pub struct Timing {
    /// Until the market was up to date. Includes one request to the node.
    pub updated: Duration,
    /// Until the best trade was known.
    pub decided: Duration,
    /// Until revm had confirmed it. Includes requests for state.
    pub simulated: Duration,
    /// Until the node had accepted the transaction.
    pub sent: Duration,
}

/// A trade that was sent.
#[derive(Debug, Clone, Copy)]
pub struct Trade {
    /// Block whose state it was found in.
    pub found_at: u64,
    /// What the pool math found.
    pub opportunity: Opportunity,
    /// Profit in revm, before gas.
    pub simulated: U256,
    /// Gas used in revm.
    pub simulated_gas: u64,
    /// Its transaction.
    pub tx: TxHash,
    /// How long it took.
    pub timing: Timing,
}

/// What a block led to.
#[derive(Debug, Clone)]
pub enum Outcome {
    /// Nothing to trade.
    Nothing,
    /// A trade is waiting for its block.
    Waiting,
    /// Found, but the simulation reverted or gave less than the pool math.
    Rejected(Opportunity),
    /// Found and simulated, but the risk module said no.
    Refused(Opportunity, Refusal),
    /// Sent.
    Sent(Trade),
}

/// A sent trade whose block arrived.
#[derive(Debug, Clone, Copy)]
pub struct Settled {
    /// The trade.
    pub trade: Trade,
    /// Its block, if it was included.
    pub block: Option<u64>,
    /// Profit according to the router's event. `None` if it reverted or was lost.
    pub profit: Option<U256>,
    /// Gas used.
    pub gas_used: u64,
}

/// The searcher's state.
#[derive(Debug)]
pub struct Searcher {
    provider: DynProvider,
    loader: Loader,
    pair: Pair,
    router: Address,
    search: Search,
    executor: Executor,
    /// Limits and losses.
    pub risk: Risk,
    market: Market,
    tip: B256,
    pending: Option<Trade>,
    /// Times the market was loaded from the node.
    pub loads: u64,
}

impl Searcher {
    /// Loads the market at the block of `head`.
    pub async fn new(
        provider: DynProvider,
        loader: Loader,
        target: Target,
        executor: Executor,
        risk: Risk,
        head: &Header,
    ) -> Result<Self> {
        let Target {
            pair,
            router,
            search,
        } = target;
        let mut searcher = Self {
            provider,
            loader,
            pair,
            router,
            search,
            executor,
            risk,
            market: Market::new(vec![], 0),
            tip: B256::ZERO,
            pending: None,
            loads: 0,
        };
        searcher.load(head).await?;
        Ok(searcher)
    }

    /// The market.
    pub fn market(&self) -> &Market {
        &self.market
    }

    async fn load(&mut self, head: &Header) -> Result<()> {
        let at = BlockId::from(head.hash);
        let mut pools = vec![];
        for (address, version) in &self.pair.pools {
            let state: State = match version {
                Version::V2 => self.loader.v2(*address, at).await?,
                Version::V3 => self.loader.v3(*address, at).await?,
            };
            pools.push((*address, state));
        }
        self.market = Market::new(pools, head.number);
        self.tip = head.hash;
        self.loads += 1;
        Ok(())
    }

    /// Brings the market to the state after `head` and returns the pools that changed.
    async fn update(&mut self, head: &Header) -> Result<BTreeSet<usize>> {
        let all = || (0..self.pair.pools.len()).collect();
        if head.hash == self.tip {
            return Ok(all());
        }
        if head.parent_hash == self.tip {
            let pools: Vec<_> = self.pair.pools.iter().map(|(a, _)| *a).collect();
            let filter = Filter::new().address(pools).at_block_hash(head.hash);
            let logs: Vec<Box<RawValue>> = self
                .provider
                .client()
                .request("eth_getLogs", (filter,))
                .await
                .map_err(rpc)?;
            let mut changed = BTreeSet::new();
            let mut intact = true;
            for log in &logs {
                let Some(update) = from_log(log.get().as_bytes())? else {
                    continue;
                };
                match self.market.apply(&update) {
                    Applied::Changed(pool) => {
                        changed.insert(pool);
                    }
                    Applied::Ignored => {}
                    Applied::Reload => intact = false,
                }
            }
            if intact {
                self.tip = head.hash;
                return Ok(changed);
            }
        }
        // A reorg, a missed block or an update that makes no sense.
        tracing::warn!(number = head.number, "loading the market again");
        let all = all();
        self.load(head).await?;
        self.executor.resync().await?;
        Ok(all)
    }

    /// Base token that `wei` costs, at the best price of the market. `None` if no pool can say.
    fn gas_in_base(&self, wei: U256) -> Option<U256> {
        let zero_for_one = self.pair.token0 == self.pair.weth;
        let pools = self.market.pools().iter();
        pools.filter_map(|(_, s)| s.quote(zero_for_one, wei)).max()
    }

    fn call(&self, o: &Opportunity, min_profit: U256, deadline: u64) -> alloy::primitives::Bytes {
        let (base, other) = if self.search.base_is_token0 {
            (self.pair.token0, self.pair.token1)
        } else {
            (self.pair.token1, self.pair.token0)
        };
        let hop = |pool: usize, token_out| abi::Hop {
            venue: match self.pair.pools[pool].1 {
                Version::V2 => 0,
                Version::V3 => 1,
            },
            pool: self.pair.pools[pool].0,
            tokenOut: token_out,
            ..Default::default()
        };
        let hops = vec![hop(o.buy, other), hop(o.sell, base)];
        arbitrage_call(base, o.amount_in, hops, min_profit, deadline)
    }

    /// Handles a new block. Settles the last trade first, if there is one.
    pub async fn on_block(&mut self, head: &Header) -> Result<(Option<Settled>, Outcome)> {
        let start = Instant::now();
        let changed = self.update(head).await?;
        let updated = start.elapsed();

        let settled = self.settle(head).await?;
        if self.pending.is_some() {
            return Ok((None, Outcome::Waiting));
        }
        let best = changed
            .iter()
            .filter_map(|pool| self.search.after_change(&self.market, *pool))
            .max_by_key(|o| o.profit);
        let decided = start.elapsed();
        let Some(found) = best else {
            return Ok((settled, Outcome::Nothing));
        };

        // The next block's time is unknown; anything later than this one will do.
        let (number, time) = (head.number + 1, head.timestamp + 1);
        let at = BlockId::from(head.hash);
        let chain_id = self.executor.chain_id;
        let mut vm = Vm::at_node(self.provider.clone(), chain_id, at, number, time)?;
        let deadline = head.timestamp + 600;
        let probe = self.call(&found, U256::ONE, deadline);
        let result = vm.call(self.executor.owner, self.router, probe, false)?;
        let simulated = start.elapsed();
        let profit = abi::arbitrageCall::abi_decode_returns(&result.output);
        let profit = match profit {
            Ok(profit) if result.success && profit == found.profit => profit,
            _ => {
                tracing::warn!(?found, output = %result.output, "simulation disagrees");
                return Ok((settled, Outcome::Rejected(found)));
            }
        };

        let base_fee = head
            .next_block_base_fee(BaseFeeParams::ethereum())
            .map_or(0, u128::from);
        let wei = U256::from(result.gas_used) * U256::from(base_fee + TIP);
        let proposal = Proposal {
            input: found.amount_in,
            gross_profit: profit,
            gas_cost: self.gas_in_base(wei).unwrap_or(U256::MAX),
            base_fee,
        };
        if let Err(refusal) = self.risk.check(&proposal) {
            return Ok((settled, Outcome::Refused(found, refusal)));
        }
        // On chain, a trade that no longer pays for its gas reverts.
        let input = self.call(&found, proposal.gas_cost + U256::ONE, deadline);
        let gas = Gas {
            // The EVM forwards at most 63/64 of the gas, and other blocks can cross more ticks.
            limit: result.gas_used * 3 / 2,
            max_fee: base_fee * 2 + TIP,
            tip: TIP,
        };
        let bundle = self.executor.bundle(Some(self.router), input, gas).await?;
        let hashes = self.executor.send(&bundle).await?;
        let trade = Trade {
            found_at: head.number,
            opportunity: found,
            simulated: profit,
            simulated_gas: result.gas_used,
            tx: hashes[0],
            timing: Timing {
                updated,
                decided,
                simulated,
                sent: start.elapsed(),
            },
        };
        self.pending = Some(trade);
        Ok((settled, Outcome::Sent(trade)))
    }

    async fn settle(&mut self, head: &Header) -> Result<Option<Settled>> {
        let Some(trade) = self.pending else {
            return Ok(None);
        };
        // The node can be ahead of the blocks handled so far. A trade only counts once the market
        // includes its block, or the same gap would be traded twice.
        let receipt = self
            .executor
            .receipt(trade.tx)
            .await?
            .filter(|r| r.block_number.is_some_and(|n| n <= head.number));
        let settled = match receipt {
            Some(receipt) => {
                let event = receipt
                    .logs()
                    .iter()
                    .filter(|log| log.address() == self.router)
                    .find_map(|log| abi::Executed::decode_log(&log.inner).ok());
                Settled {
                    trade,
                    block: receipt.block_number,
                    profit: event.map(|e| e.profit),
                    gas_used: receipt.gas_used,
                }
            }
            None if head.number > trade.found_at + PATIENCE || head.number <= trade.found_at => {
                self.executor.resync().await?;
                Settled {
                    trade,
                    block: None,
                    profit: None,
                    gas_used: 0,
                }
            }
            None => return Ok(None),
        };
        self.pending = None;
        let burned = settled.profit.is_none().then(|| {
            let price = u128::from(head.base_fee_per_gas.unwrap_or_default()) + TIP;
            self.gas_in_base(U256::from(settled.gas_used) * U256::from(price))
                .unwrap_or_default()
        });
        self.risk.record(burned);
        Ok(Some(settled))
    }
}
