//! `hm-types`: the messages every HyperMesh service agrees on.
//!
//! [`Order`] and [`Fill`] mirror `contracts/evm/src/libraries/IntentTypes.sol`. Amounts are integer
//! base units. Digests here must equal the ones the contracts compute; the end-to-end suite checks
//! that against the deployed contracts, and the tests below against vectors made with Foundry.
#![deny(clippy::float_arithmetic)]

use alloy::primitives::{Address, B256, Signature, keccak256};
use alloy::sol;
use alloy::sol_types::{Eip712Domain, SolStruct, eip712_domain};
use serde::{Deserialize, Serialize};

pub mod domains;

sol! {
    /// A cross-chain swap intent signed by `user` on the origin chain.
    #[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Order {
        address user;
        address inputToken;
        uint256 inputAmount;
        uint64 destinationDomain;
        bytes32 outputToken;
        uint64 minOutputAmount;
        bytes32 recipient;
        address exclusiveSolver;
        uint256 nonce;
        uint64 openDeadline;
        uint64 fillDeadline;
    }

    /// A destination fill as observed at finality.
    #[derive(Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Fill {
        bytes32 intentId;
        address escrow;
        uint64 destinationDomain;
        bytes32 destinationTxRef;
        bytes32 outputToken;
        uint64 outputAmount;
        bytes32 recipient;
        address solver;
        uint64 fillTimestamp;
    }

    /// Lifecycle of an intent; the discriminants are the contract's.
    #[derive(Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
    enum Status {
        /// Unknown intent.
        None,
        /// Funded, waiting for a solver.
        Open,
        /// A solver locked a bond.
        Claimed,
        /// The solver was paid.
        Settled,
        /// The user got the input back.
        Refunded,
        /// The user cancelled before a claim.
        Cancelled,
    }

    /// The part of `IntentEscrow.sol` the services use.
    #[sol(rpc)]
    #[derive(Debug)]
    contract IntentEscrow {
        struct IntentState { Status status; address solver; }

        event IntentOpened(bytes32 indexed intentId, address indexed user, Order order, bool viaPermit2);
        event IntentClaimed(bytes32 indexed intentId, address indexed solver);
        event IntentSettled(bytes32 indexed intentId, address indexed solver, bytes32 destinationTxRef, uint64 outputAmount, bytes32 attestationDigest);
        event IntentRefunded(bytes32 indexed intentId, address indexed user, bool solverSlashed);
        event IntentCancelled(bytes32 indexed intentId, address indexed user);
        event InvalidFillReported(bytes32 indexed intentId, address indexed solver, bytes32 destinationTxRef, bytes32 attestationDigest);

        error InvalidStatus(bytes32 intentId, Status status);
        error FillDeadlinePassed(uint64 fillDeadline);
        error NotExclusiveSolver(address expected);
        error RefundNotYetAvailable(uint64 availableAt);
        error FillMismatch(bytes32 intentId);
        error FillMatchesOrder(bytes32 intentId);
        error WrongSolver(address expected, address actual);
        error InvalidSignature();
        error NonceAlreadyUsed(address user, uint256 nonce);

        function open(Order calldata order, bytes calldata signature) external returns (bytes32);
        function claim(Order calldata order) external returns (bytes32);
        function settle(Order calldata order, Fill calldata fill, bytes[] calldata signatures) external;
        function reportInvalidFill(Order calldata order, Fill calldata fill, bytes[] calldata signatures) external;
        function refund(Order calldata order) external;
        function cancel(Order calldata order) external;
        function setInputToken(address token, bool allowed) external;
        function setDestinationDomain(uint64 domain, bool supported) external;
        function getIntentId(Order calldata order) external view returns (bytes32);
        function intentState(bytes32 id) external view returns (IntentState memory);
        function settlementGrace() external view returns (uint64);
        function verifier() external view returns (address);
        function registry() external view returns (address);
        function escrowedBalance(address token) external view returns (uint256);
    }

    /// The part of `SettlementVerifier.sol` the services use.
    #[sol(rpc)]
    #[derive(Debug)]
    contract SettlementVerifier {
        error InsufficientSignatures(uint256 valid, uint256 threshold);
        error SignersNotSorted();
        error UnknownSigner(address signer);

        function signers() external view returns (address[] memory);
        function threshold() external view returns (uint8);
        function fillDigest(Fill calldata fill) external view returns (bytes32);
    }

    /// The part of `SolverRegistry.sol` the services use.
    #[sol(rpc)]
    #[derive(Debug)]
    contract SolverRegistry {
        error NotRegistered();
        error InsufficientFreeStake(uint256 free, uint256 required);

        function bindEscrow(address escrow) external;
        function register(uint128 amount) external;
        function canClaim(address solver) external view returns (bool);
        function freeStake(address solver) external view returns (uint256);
        function stakeToken() external view returns (address);
        function bondPerIntent() external view returns (uint128);
    }

    /// Standard token calls, plus `mint` of the test-only `MockERC20`.
    #[sol(rpc)]
    #[derive(Debug)]
    contract Erc20 {
        function balanceOf(address account) external view returns (uint256);
        function approve(address spender, uint256 value) external returns (bool);
        function mint(address to, uint256 amount) external;
    }
}

/// Domain tag of the message that lets a destination account fill in a solver's name.
pub const FILL_AUTH_TAG: &[u8] = b"HyperMesh:FillAuth:v1";

/// The origin deployment an order or attestation is bound to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Origin {
    /// EVM chain id.
    pub chain_id: u64,
    /// `IntentEscrow` address.
    pub escrow: Address,
    /// `SettlementVerifier` address.
    pub verifier: Address,
}

impl Origin {
    /// EIP-712 domain of orders.
    pub fn order_domain(&self) -> Eip712Domain {
        eip712_domain! {
            name: "HyperMesh IntentEscrow",
            version: "1",
            chain_id: self.chain_id,
            verifying_contract: self.escrow,
        }
    }

    /// EIP-712 domain of attestations.
    pub fn fill_domain(&self) -> Eip712Domain {
        eip712_domain! {
            name: "HyperMesh SettlementVerifier",
            version: "1",
            chain_id: self.chain_id,
            verifying_contract: self.verifier,
        }
    }

    /// The intent id, which is also the digest the user signs.
    pub fn intent_id(&self, order: &Order) -> B256 {
        order.eip712_signing_hash(&self.order_domain())
    }

    /// The digest attesters sign.
    pub fn fill_digest(&self, fill: &Fill) -> B256 {
        fill.eip712_signing_hash(&self.fill_domain())
    }
}

/// What a destination chain's fill record says. It carries no judgement about the order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ObservedFill {
    /// The intent that was filled.
    pub intent_id: B256,
    /// Solana: fill record address. Sui: digest of the transaction that created the record.
    pub tx_ref: B256,
    /// Token delivered.
    pub output_token: B256,
    /// Amount delivered.
    pub output_amount: u64,
    /// Account that received it.
    pub recipient: B256,
    /// Solver's origin address, authenticated by the fill program.
    pub solver: Address,
    /// Destination block time, unix seconds.
    pub timestamp: u64,
}

impl ObservedFill {
    /// The attestation message for an intent of `escrow`.
    pub fn into_fill(self, escrow: Address, destination_domain: u64) -> Fill {
        Fill {
            intentId: self.intent_id,
            escrow,
            destinationDomain: destination_domain,
            destinationTxRef: self.tx_ref,
            outputToken: self.output_token,
            outputAmount: self.output_amount,
            recipient: self.recipient,
            solver: self.solver,
            fillTimestamp: self.timestamp,
        }
    }
}

/// Same rule as `IntentEscrow._termsSatisfied`: decides between `settle` and `reportInvalidFill`.
pub fn terms_satisfied(order: &Order, fill: &Fill) -> bool {
    fill.destinationDomain == order.destinationDomain
        && fill.outputToken == order.outputToken
        && fill.recipient == order.recipient
        && fill.outputAmount >= order.minOutputAmount
        && fill.fillTimestamp <= order.fillDeadline
}

/// `keccak256(tag || fill program || intent id || filling account)`, signed by the solver's EVM key.
/// `fill_program` is the Solana program id or the address of Sui's shared `Filler` object.
pub fn fill_auth_digest(fill_program: B256, intent_id: B256, filler: B256) -> B256 {
    let mut message = Vec::with_capacity(FILL_AUTH_TAG.len() + 96);
    message.extend_from_slice(FILL_AUTH_TAG);
    message.extend_from_slice(fill_program.as_slice());
    message.extend_from_slice(intent_id.as_slice());
    message.extend_from_slice(filler.as_slice());
    keccak256(message)
}

/// One attester's signature over a fill.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Attestation {
    /// The attested fill.
    pub fill: Fill,
    /// Claimed signer; always check it with [`Attestation::verify`].
    pub signer: Address,
    /// Signature over [`Origin::fill_digest`].
    pub signature: Signature,
}

/// Why an attestation was rejected.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum AttestationError {
    /// The signature doesn't recover to the claimed signer.
    #[error("signature does not match the claimed signer")]
    BadSignature,
    /// The signature has a high `s` value, which the contracts reject.
    #[error("malleable signature")]
    HighS,
}

impl Attestation {
    /// Checks that `signer` signed exactly this fill for this origin.
    pub fn verify(&self, origin: &Origin) -> Result<(), AttestationError> {
        if self.signature.normalize_s().is_some() {
            return Err(AttestationError::HighS);
        }
        match self
            .signature
            .recover_address_from_prehash(&origin.fill_digest(&self.fill))
        {
            Ok(address) if address == self.signer => Ok(()),
            _ => Err(AttestationError::BadSignature),
        }
    }
}

#[cfg(test)]
mod tests;
