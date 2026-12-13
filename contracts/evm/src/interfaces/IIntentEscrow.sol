// SPDX-License-Identifier: MIT
pragma solidity 0.8.39;

import {Fill, Order} from "../libraries/IntentTypes.sol";

/// @notice Origin-chain escrow for HyperMesh cross-chain intents.
interface IIntentEscrow {
    enum Status {
        None,
        Open,
        Claimed,
        Settled,
        Refunded,
        Cancelled
    }

    event IntentOpened(
        bytes32 indexed intentId, address indexed user, Order order, bool viaPermit2
    );
    event IntentClaimed(bytes32 indexed intentId, address indexed solver);
    event IntentSettled(
        bytes32 indexed intentId,
        address indexed solver,
        bytes32 destinationTxRef,
        uint64 outputAmount,
        bytes32 attestationDigest
    );
    event IntentRefunded(bytes32 indexed intentId, address indexed user, bool solverSlashed);
    event IntentCancelled(bytes32 indexed intentId, address indexed user);
    event InvalidFillReported(
        bytes32 indexed intentId,
        address indexed solver,
        bytes32 destinationTxRef,
        bytes32 attestationDigest
    );
    event NonceInvalidated(address indexed user, uint256 nonce);
    event InputTokenSet(address indexed token, bool allowed);
    event DestinationDomainSet(uint64 indexed domain, bool supported);

    error ZeroAmount();
    error ZeroAddress();
    error TokenNotAllowed(address token);
    error DomainNotSupported(uint64 domain);
    error OpenDeadlinePassed(uint64 openDeadline);
    error InvalidFillDeadline(uint64 fillDeadline);
    error InvalidSignature();
    error NonceAlreadyUsed(address user, uint256 nonce);
    error UnexpectedTransferAmount(uint256 expected, uint256 received);
    error InvalidStatus(bytes32 intentId, Status status);
    error FillDeadlinePassed(uint64 fillDeadline);
    error NotExclusiveSolver(address expected);
    error NotUser();
    error RefundNotYetAvailable(uint64 availableAt);
    error FillMismatch(bytes32 intentId);
    error FillMatchesOrder(bytes32 intentId);
    error WrongSolver(address expected, address actual);
    error InvalidConfig();
}
