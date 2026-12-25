//! `hm-ingest`: loads pools from an EVM node and follows their logs over a WebSocket. Read-only.
#![deny(clippy::float_arithmetic)]

use std::path::Path;

use alloy::eips::BlockId;
use alloy::network::TransactionBuilder;
use alloy::primitives::{Address, Bytes, U256};
use alloy::providers::{DynProvider, Provider, ProviderBuilder, WsConnect};
use alloy::rpc::types::TransactionRequest;
use alloy::sol_types::{SolCall, SolValue};
use hm_chains::{ChainError, Result};
use hm_evm_sim::v3::{MAX_TICK, Pool, Tick};
use hm_strategies::market::State;

mod abi {
    alloy::sol! {
        function fee() returns (uint24);
        function tickSpacing() returns (int24);
        function getReserves() returns (uint112 reserve0, uint112 reserve1, uint32 time);
    }
}

/// Ticks per answer of the lens.
const PAGE: usize = 350;

fn rpc(error: impl std::fmt::Display) -> ChainError {
    ChainError::Rpc(error.to_string())
}

fn bad(what: &str) -> ChainError {
    ChainError::Data(what.into())
}

/// Connects over a WebSocket, without a key.
pub async fn connect(url: &str) -> Result<DynProvider> {
    let provider = ProviderBuilder::new().connect_ws(WsConnect::new(url));
    Ok(provider.await.map_err(rpc)?.erased())
}

/// Reads the state of pools at a block.
#[derive(Debug, Clone)]
pub struct Loader {
    provider: DynProvider,
    lens: Bytes,
}

impl Loader {
    /// `artifacts` is Foundry's output directory, with `PoolLens` built.
    pub fn new(provider: DynProvider, artifacts: &Path) -> Result<Self> {
        let path = artifacts.join("PoolLens.sol/PoolLens.json");
        let text = std::fs::read(&path).map_err(|e| {
            ChainError::Config(format!("{}: {e}. Run `forge build`.", path.display()))
        })?;
        let json: serde_json::Value = serde_json::from_slice(&text).map_err(rpc)?;
        let lens = json["bytecode"]["object"]
            .as_str()
            .and_then(|code| code.parse().ok())
            .ok_or_else(|| bad("PoolLens artifact without bytecode"))?;
        Ok(Self { provider, lens })
    }

    async fn call<C: SolCall>(&self, pool: Address, call: C, at: BlockId) -> Result<C::Return> {
        let tx = TransactionRequest::default()
            .with_to(pool)
            .with_input(call.abi_encode());
        let data = self.provider.call(tx).block(at).await.map_err(rpc)?;
        C::abi_decode_returns(&data).map_err(rpc)
    }

    /// A Uniswap v2 pair.
    pub async fn v2(&self, pair: Address, at: BlockId) -> Result<State> {
        let r = self.call(pair, abi::getReservesCall {}, at).await?;
        Ok(State::V2(U256::from(r.reserve0), U256::from(r.reserve1)))
    }

    /// A Uniswap v3 pool with all its ticks. `at` should be a block hash, so that all pages show the
    /// same state.
    pub async fn v3(&self, pool: Address, at: BlockId) -> Result<State> {
        let fee = self.call(pool, abi::feeCall {}, at).await?.to::<u32>();
        let spacing = self.call(pool, abi::tickSpacingCall {}, at).await?.as_i32();
        let mut ticks = Vec::new();
        loop {
            let code = [
                self.lens.to_vec(),
                (pool, U256::from(ticks.len())).abi_encode_params(),
            ]
            .concat();
            let tx = TransactionRequest::default().with_deploy_code(code);
            let page = self.provider.call(tx).block(at).await.map_err(rpc)?;
            let words: Vec<U256> = page
                .as_chunks::<32>()
                .0
                .iter()
                .map(|word| U256::from_be_bytes(*word))
                .collect();
            // sqrtPrice, tick, liquidity, offset, length, then two words per tick.
            let [price, tick, liquidity, _, _, rest @ ..] = words.as_slice() else {
                return Err(bad("short answer of the pool lens"));
            };
            let found = rest.len() / 2;
            for pair in rest.as_chunks::<2>().0 {
                ticks.push(Tick {
                    index: low_i32(pair[0] >> 128),
                    net: low_u128(pair[0]).cast_signed(),
                    gross: low_u128(pair[1]),
                });
            }
            if found < PAGE {
                return Ok(State::V3(Pool {
                    fee,
                    spacing,
                    sqrt_price: *price,
                    tick: low_i32(*tick),
                    liquidity: low_u128(*liquidity),
                    ticks,
                    known: (-MAX_TICK, MAX_TICK),
                }));
            }
        }
    }
}

fn low_u128(word: U256) -> u128 {
    word.wrapping_to()
}

/// The lowest 32 bits of a sign-extended number.
fn low_i32(word: U256) -> i32 {
    word.wrapping_to::<u32>().cast_signed()
}
