// SPDX-License-Identifier: MIT
pragma solidity 0.8.39;

import {Ownable, Ownable2Step} from "@openzeppelin/contracts/access/Ownable2Step.sol";
import {ECDSA} from "@openzeppelin/contracts/utils/cryptography/ECDSA.sol";
import {EIP712} from "@openzeppelin/contracts/utils/cryptography/EIP712.sol";

import {ISettlementVerifier} from "../interfaces/ISettlementVerifier.sol";
import {Fill, IntentTypes} from "../libraries/IntentTypes.sol";

/// @title SettlementVerifier
/// @notice Verifies M-of-N attester signatures over EIP-712 `Fill` messages.
/// @dev TRUST MODEL (ADR-0005): this is a trusted committee, not a trustless bridge. A colluding
///      set of `threshold` attesters can attest a fill that never happened. The committee must be a
///      strict majority (2·threshold > n), so a compromised minority can never settle.
///      Domain separation: the EIP-712 domain binds chainId and this verifier's address; the
///      message binds the escrow, intent id, destination domain and tx reference, so an attestation
///      can't be replayed on another chain, verifier, escrow or intent.
///      Committee changes go through a propose → timelock → execute flow.
contract SettlementVerifier is ISettlementVerifier, EIP712, Ownable2Step {
    using IntentTypes for Fill;

    uint256 public constant MAX_SIGNERS = 32;
    uint64 public constant MIN_ROTATION_DELAY = 1 hours;
    uint64 public constant MAX_ROTATION_DELAY = 30 days;

    /// Delay between proposing and executing a committee change.
    uint64 public immutable rotationDelay;

    /// Incremented on every executed committee change.
    uint64 public epoch;
    uint8 public threshold;
    address[] internal _signers;
    mapping(address => bool) public isSigner;

    struct PendingCommittee {
        address[] signers;
        uint8 threshold;
        uint64 eta;
    }

    PendingCommittee internal _pending;

    constructor(address owner_, address[] memory signers_, uint8 threshold_, uint64 rotationDelay_)
        EIP712("HyperMesh SettlementVerifier", "1")
        Ownable(owner_)
    {
        if (rotationDelay_ < MIN_ROTATION_DELAY || rotationDelay_ > MAX_ROTATION_DELAY) {
            revert InvalidDelay();
        }
        rotationDelay = rotationDelay_;
        _setCommittee(signers_, threshold_);
    }

    // ------------------------------------------------------------------ verification

    /// @inheritdoc ISettlementVerifier
    function fillDigest(Fill calldata fill) public view returns (bytes32) {
        return _hashTypedDataV4(fill.hash());
    }

    /// @inheritdoc ISettlementVerifier
    function verifyFill(Fill calldata fill, bytes[] calldata signatures)
        external
        view
        returns (bytes32 digest)
    {
        digest = fillDigest(fill);
        uint256 t = threshold;
        if (signatures.length < t) revert InsufficientSignatures(signatures.length, t);
        address last = address(0);
        for (uint256 i = 0; i < signatures.length; ++i) {
            // OZ ECDSA rejects malleable (high-s) signatures and invalid v / zero-address recovery.
            address signer = ECDSA.recoverCalldata(digest, signatures[i]);
            if (signer <= last) revert SignersNotSorted();
            if (!isSigner[signer]) revert UnknownSigner(signer);
            last = signer;
        }
        // Every signature is from a distinct, current member and there are at least `threshold`.
    }

    // ------------------------------------------------------------------ committee rotation

    function proposeCommittee(address[] calldata signers_, uint8 threshold_) external onlyOwner {
        if (_pending.eta != 0) revert PendingCommitteeExists();
        _validateCommittee(signers_, threshold_);
        // forge-lint: disable-next-line(unsafe-typecast) block.timestamp < 2^64 for ~5.8e11 years
        uint64 eta = uint64(block.timestamp) + rotationDelay;
        _pending.signers = signers_;
        _pending.threshold = threshold_;
        _pending.eta = eta;
        emit CommitteeProposed(epoch + 1, signers_, threshold_, eta);
    }

    function cancelCommittee() external onlyOwner {
        if (_pending.eta == 0) revert NoPendingCommittee();
        delete _pending;
        emit CommitteeCancelled(epoch + 1);
    }

    /// @notice Anyone may execute a proposed change once its timelock has elapsed.
    function executeCommittee() external {
        uint64 eta = _pending.eta;
        // slither-disable-next-line incorrect-equality,timestamp (zero sentinel; triage S-2)
        if (eta == 0) revert NoPendingCommittee();
        if (block.timestamp < eta) revert TimelockNotElapsed(eta);
        address[] memory next = _pending.signers;
        uint8 nextThreshold = _pending.threshold;
        delete _pending;
        _setCommittee(next, nextThreshold);
    }

    // ------------------------------------------------------------------ views

    function signers() external view returns (address[] memory) {
        return _signers;
    }

    function pendingCommittee() external view returns (PendingCommittee memory) {
        return _pending;
    }

    function domainSeparator() external view returns (bytes32) {
        return _domainSeparatorV4();
    }

    // ------------------------------------------------------------------ internal

    function _setCommittee(address[] memory signers_, uint8 threshold_) internal {
        _validateCommittee(signers_, threshold_);
        uint256 n = _signers.length;
        for (uint256 i = 0; i < n; ++i) {
            isSigner[_signers[i]] = false;
        }
        delete _signers;
        for (uint256 i = 0; i < signers_.length; ++i) {
            _signers.push(signers_[i]);
            isSigner[signers_[i]] = true;
        }
        threshold = threshold_;
        epoch += 1;
        emit CommitteeUpdated(epoch, signers_, threshold_);
    }

    /// @dev Signers strictly ascending (no duplicates, no zero address), 1 ≤ n ≤ 32,
    ///      strict majority threshold: n/2 < threshold ≤ n.
    function _validateCommittee(address[] memory signers_, uint8 threshold_) internal pure {
        uint256 n = signers_.length;
        // slither-disable-next-line incorrect-equality (array length check; triage S-2)
        if (n == 0 || n > MAX_SIGNERS) revert InvalidCommittee();
        if (threshold_ > n || 2 * uint256(threshold_) <= n) revert InvalidCommittee();
        address last = address(0);
        for (uint256 i = 0; i < n; ++i) {
            if (signers_[i] <= last) revert InvalidCommittee();
            last = signers_[i];
        }
    }
}
