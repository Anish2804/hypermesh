// SPDX-License-Identifier: MIT
pragma solidity 0.8.39;

/// @notice Staked, bonded solver registry. Only the bound escrow can lock, release or slash bonds.
interface ISolverRegistry {
    /// Objective, on-chain-verifiable slashing reasons (docs/specs/slashing.md).
    enum SlashReason {
        /// Claimed an intent and no valid fill was settled before fillDeadline + grace.
        FailedToFill,
        /// The committee attested a fill by this solver that violates the order terms.
        InvalidFill
    }

    event SolverRegistered(address indexed solver, uint256 stake);
    event StakeAdded(address indexed solver, uint256 amount, uint256 newStake);
    event WithdrawalRequested(address indexed solver, uint256 amount, uint64 withdrawableAt);
    event Withdrawn(address indexed solver, uint256 amount);
    event BondLocked(address indexed solver, bytes32 indexed intentId, uint256 amount);
    event BondReleased(address indexed solver, bytes32 indexed intentId, uint256 amount);
    event Slashed(
        address indexed solver,
        bytes32 indexed intentId,
        uint256 amount,
        address recipient,
        SlashReason reason
    );
    event EscrowBound(address indexed escrow);

    error AlreadyRegistered();
    error NotRegistered();
    error StakeBelowMinimum(uint256 stake, uint256 minimum);
    error InsufficientFreeStake(uint256 free, uint256 required);
    error ZeroAmount();
    error WithdrawalNotReady(uint64 withdrawableAt);
    error NothingToWithdraw();
    error OnlyEscrow();
    error EscrowAlreadyBound();
    error ZeroAddress();
    error BondExists(bytes32 intentId);
    error NoBond(bytes32 intentId);
    error InvalidConfig();

    function lockBond(address solver, bytes32 intentId) external;

    function releaseBond(bytes32 intentId) external returns (address solver, uint256 amount);

    function slash(bytes32 intentId, address recipient, SlashReason reason)
        external
        returns (address solver, uint256 amount);
}
