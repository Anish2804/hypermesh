// SPDX-License-Identifier: MIT
pragma solidity 0.8.39;

import {Fill} from "../libraries/IntentTypes.sol";

/// @notice M-of-N attester committee verifier (trusted-committee model, ADR-0005).
interface ISettlementVerifier {
    event CommitteeProposed(uint64 indexed epoch, address[] signers, uint8 threshold, uint64 eta);
    event CommitteeCancelled(uint64 indexed epoch);
    event CommitteeUpdated(uint64 indexed epoch, address[] signers, uint8 threshold);

    error InvalidCommittee();
    error InsufficientSignatures(uint256 valid, uint256 threshold);
    error SignersNotSorted();
    error UnknownSigner(address signer);
    error NoPendingCommittee();
    error TimelockNotElapsed(uint64 eta);
    error PendingCommitteeExists();
    error InvalidDelay();

    /// @notice Verifies `signatures` from at least `threshold` distinct committee members over the
    ///         EIP-712 digest of `fill`. Reverts on failure; returns the digest on success.
    /// @dev Signatures must be ordered by strictly increasing signer address (no duplicates).
    function verifyFill(Fill calldata fill, bytes[] calldata signatures)
        external
        view
        returns (bytes32 digest);

    function fillDigest(Fill calldata fill) external view returns (bytes32);
}
