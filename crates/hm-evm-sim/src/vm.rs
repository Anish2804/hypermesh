//! Runs calls against contract state in revm.

use alloy::eips::BlockId;
use alloy::network::Ethereum;
use alloy::primitives::{Address, Bytes, Log, U256};
use alloy::providers::DynProvider;
use revm::bytecode::Bytecode;
use revm::context::{BlockEnv, CfgEnv, Context, TxEnv};
use revm::context_interface::result::ExecutionResult;
use revm::database::{AlloyDB, CacheDB};
use revm::database_interface::{DatabaseRef, EmptyDB, WrapDatabaseAsync};
use revm::primitives::hardfork::SpecId;
use revm::state::AccountInfo;
use revm::{ExecuteCommitEvm, ExecuteEvm, MainBuilder, MainContext};

/// Default gas per call, just under the most a mainnet transaction may use (EIP-7825, 2^24).
const GAS_LIMIT: u64 = 16_000_000;

/// The call couldn't be run at all. A revert is not an error.
#[derive(Debug, thiserror::Error)]
#[error("simulation: {0}")]
pub struct SimError(String);

/// How a call ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Outcome {
    /// Whether it succeeded.
    pub success: bool,
    /// Return or revert data.
    pub output: Bytes,
    /// Gas paid for.
    pub gas_used: u64,
    /// Events, if it succeeded.
    pub logs: Vec<Log>,
}

/// Contract state in memory and the block it is seen in.
#[derive(Debug, Clone)]
pub struct Vm<D = EmptyDB> {
    db: CacheDB<D>,
    /// Chain id. Not 1: nothing here is meant for mainnet (ADR-0001).
    pub chain_id: u64,
    /// Block number.
    pub number: u64,
    /// Block time in seconds.
    pub timestamp: u64,
    /// Gas available to each call.
    pub gas_limit: u64,
}

/// State read from a node when it is first needed.
pub type NodeState = WrapDatabaseAsync<AlloyDB<Ethereum, DynProvider>>;

impl Vm<NodeState> {
    /// The state after `block` as `provider` has it, for calls in the block after it. Must be used
    /// inside a multi-threaded tokio runtime.
    pub fn at_node(
        provider: DynProvider,
        chain_id: u64,
        block: BlockId,
        number: u64,
        timestamp: u64,
    ) -> Result<Self, SimError> {
        let db = WrapDatabaseAsync::new(AlloyDB::new(provider, block))
            .ok_or_else(|| SimError("needs a multi-threaded runtime".into()))?;
        Ok(Self::with(db, chain_id, number, timestamp))
    }
}

impl Vm {
    /// No accounts.
    pub fn new(chain_id: u64, number: u64, timestamp: u64) -> Self {
        Self::with(EmptyDB::default(), chain_id, number, timestamp)
    }
}

impl<D: DatabaseRef> Vm<D>
where
    D::Error: std::fmt::Debug,
{
    fn with(state: D, chain_id: u64, number: u64, timestamp: u64) -> Self {
        Self {
            db: CacheDB::new(state),
            chain_id,
            number,
            timestamp,
            gas_limit: GAS_LIMIT,
        }
    }

    /// Creates or replaces an account. Its storage stays.
    pub fn set_account(&mut self, address: Address, code: Bytes, balance: U256, nonce: u64) {
        let mut info = AccountInfo::from_bytecode(Bytecode::new_legacy(code));
        info.balance = balance;
        info.nonce = nonce;
        self.db.insert_contract(&mut info);
        self.db.insert_account_info(address, info);
    }

    /// Writes a storage slot.
    pub fn set_storage(
        &mut self,
        address: Address,
        slot: U256,
        value: U256,
    ) -> Result<(), SimError> {
        self.db
            .insert_account_storage(address, slot, value)
            .map_err(|e| SimError(format!("{e:?}")))
    }

    /// Calls `to` as `from`, without gas costs or nonce checks. With `commit`, later calls see the
    /// effects.
    pub fn call(
        &mut self,
        from: Address,
        to: Address,
        data: Bytes,
        commit: bool,
    ) -> Result<Outcome, SimError> {
        let mut cfg = CfgEnv::new_with_spec(SpecId::PRAGUE).with_chain_id(self.chain_id);
        cfg.disable_nonce_check = true;
        let block = BlockEnv {
            number: U256::from(self.number),
            timestamp: U256::from(self.timestamp),
            basefee: 0,
            ..Default::default()
        };
        let failed = |e: &dyn std::fmt::Debug| SimError(format!("{e:?}"));
        let tx = TxEnv::builder()
            .caller(from)
            .call(to)
            .data(data)
            .gas_limit(self.gas_limit)
            .chain_id(Some(self.chain_id))
            .build()
            .map_err(|e| failed(&e))?;
        let mut evm = Context::mainnet()
            .with_db(&mut self.db)
            .with_cfg(cfg)
            .with_block(block)
            .build_mainnet();
        let result: ExecutionResult = if commit {
            evm.transact_commit(tx).map_err(|e| failed(&e))?
        } else {
            evm.transact(tx).map_err(|e| failed(&e))?.result
        };
        Ok(Outcome {
            success: result.is_success(),
            gas_used: result.tx_gas_used(),
            output: result.output().cloned().unwrap_or_default(),
            logs: result.into_logs(),
        })
    }
}
