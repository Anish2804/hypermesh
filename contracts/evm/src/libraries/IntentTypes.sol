// SPDX-License-Identifier: MIT
pragma solidity 0.8.39;

/// @notice A cross-chain swap intent signed by `user` on the origin (EVM) chain.
/// @dev Destination-side values use 32-byte identifiers (Solana pubkeys / Sui addresses and coin
///      types) and u64 amounts, matching SPL token and Sui `Coin<T>` balance widths, so every
///      order that can be opened can also be filled. See docs/specs/intent-lifecycle.md.
struct Order {
    /// Owner of the escrowed funds and refund recipient.
    address user;
    /// ERC-20 escrowed on the origin chain (must be allow-listed by the escrow owner).
    address inputToken;
    /// Escrowed amount in `inputToken` base units.
    uint256 inputAmount;
    /// HyperMesh destination domain id (docs/specs/domains.md), e.g. Solana devnet, Sui testnet.
    uint64 destinationDomain;
    /// Destination token: SPL mint pubkey or hash of the Sui coin type.
    bytes32 outputToken;
    /// Minimum amount the recipient must receive on the destination, in destination base units.
    uint64 minOutputAmount;
    /// Destination recipient (32-byte account / address).
    bytes32 recipient;
    /// If non-zero, only this solver may claim the intent.
    address exclusiveSolver;
    /// Unordered nonce (bitmap per user); shared with Permit2's nonce when funded via Permit2.
    uint256 nonce;
    /// The order must be opened on-chain at or before this time.
    uint64 openDeadline;
    /// The fill must happen (destination block time) at or before this time; refundable after it.
    uint64 fillDeadline;
}

/// @notice A destination-chain fill, as observed at finality and signed by the attester committee.
struct Fill {
    /// EIP-712 digest of the order on the origin escrow (the intent id).
    bytes32 intentId;
    /// Origin escrow the intent lives in (a verifier can serve several escrows).
    address escrow;
    /// Destination domain the fill happened on.
    uint64 destinationDomain;
    /// 32-byte reference to the destination transaction (Sui digest; sha256 of the Solana signature).
    bytes32 destinationTxRef;
    /// Token actually delivered.
    bytes32 outputToken;
    /// Amount actually delivered.
    uint64 outputAmount;
    /// Account that actually received the output.
    bytes32 recipient;
    /// Origin-chain address of the solver that performed the fill (recorded by the destination program).
    address solver;
    /// Destination block time of the fill.
    uint64 fillTimestamp;
}

/// @notice EIP-712 type strings and struct hashing for HyperMesh messages.
library IntentTypes {
    bytes internal constant ORDER_TYPE = "Order(address user,address inputToken,uint256 inputAmount,"
        "uint64 destinationDomain,bytes32 outputToken,uint64 minOutputAmount,bytes32 recipient,"
        "address exclusiveSolver,uint256 nonce,uint64 openDeadline,uint64 fillDeadline)";

    bytes32 internal constant ORDER_TYPEHASH = keccak256(ORDER_TYPE);

    /// @dev Permit2 witness type string: "<Type> witness)" + referenced types in alphabetical order
    ///      (Order < TokenPermissions), as required by Permit2's PermitHash.hashWithWitness.
    string internal constant PERMIT2_WITNESS_TYPE_STRING = string(
        abi.encodePacked(
            "Order witness)", ORDER_TYPE, "TokenPermissions(address token,uint256 amount)"
        )
    );

    bytes32 internal constant FILL_TYPEHASH = keccak256(
        "Fill(bytes32 intentId,address escrow,uint64 destinationDomain,bytes32 destinationTxRef,"
        "bytes32 outputToken,uint64 outputAmount,bytes32 recipient,address solver,uint64 fillTimestamp)"
    );

    function hash(Order calldata o) internal pure returns (bytes32) {
        return keccak256(
            abi.encode(
                ORDER_TYPEHASH,
                o.user,
                o.inputToken,
                o.inputAmount,
                o.destinationDomain,
                o.outputToken,
                o.minOutputAmount,
                o.recipient,
                o.exclusiveSolver,
                o.nonce,
                o.openDeadline,
                o.fillDeadline
            )
        );
    }

    function hash(Fill calldata f) internal pure returns (bytes32) {
        return keccak256(
            abi.encode(
                FILL_TYPEHASH,
                f.intentId,
                f.escrow,
                f.destinationDomain,
                f.destinationTxRef,
                f.outputToken,
                f.outputAmount,
                f.recipient,
                f.solver,
                f.fillTimestamp
            )
        );
    }
}
