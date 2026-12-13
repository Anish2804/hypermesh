// SPDX-License-Identifier: MIT
pragma solidity 0.8.39;

import {Ownable, Ownable2Step} from "@openzeppelin/contracts/access/Ownable2Step.sol";
import {IERC20} from "@openzeppelin/contracts/token/ERC20/IERC20.sol";
import {SafeERC20} from "@openzeppelin/contracts/token/ERC20/utils/SafeERC20.sol";
import {ReentrancyGuardTransient} from "@openzeppelin/contracts/utils/ReentrancyGuardTransient.sol";

import {ISolverRegistry} from "../interfaces/ISolverRegistry.sol";

/// @title SolverRegistry
/// @notice Solvers stake `stakeToken`; claiming an intent locks a fixed bond out of free stake.
///         Locked bonds can't be withdrawn, are released on a valid settlement, and are slashed
///         only for objective, on-chain-verifiable failures reported by the bound escrow.
/// @dev Accounting per solver: `stake` (slashable, includes `locked`) and `pendingWithdrawal`
///      (requested, cooling down, no longer slashable or bondable). Conservation invariant:
///      stakeToken.balanceOf(this) == Σ(stake + pendingWithdrawal) (assuming no direct transfers;
///      surplus from direct transfers is never credited to anyone).
contract SolverRegistry is ISolverRegistry, Ownable2Step, ReentrancyGuardTransient {
    using SafeERC20 for IERC20;

    struct SolverInfo {
        uint128 stake;
        uint128 locked;
        uint128 pendingWithdrawal;
        uint64 withdrawableAt;
        uint32 successfulFills;
        uint32 slashes;
        bool registered;
    }

    struct Bond {
        address solver;
        uint128 amount;
    }

    /// Upper bound on the withdrawal cooldown accepted at deployment.
    uint64 public constant MAX_COOLDOWN = 30 days;

    IERC20 public immutable stakeToken;
    uint128 public immutable minStake;
    uint128 public immutable bondPerIntent;
    uint64 public immutable withdrawalCooldown;

    /// The only contract allowed to lock, release and slash bonds. Bound once by the owner.
    address public escrow;

    mapping(address solver => SolverInfo) internal _solvers;
    mapping(bytes32 intentId => Bond) public bonds;

    modifier onlyEscrow() {
        if (msg.sender != escrow) revert OnlyEscrow();
        _;
    }

    constructor(
        address owner_,
        IERC20 stakeToken_,
        uint128 minStake_,
        uint128 bondPerIntent_,
        uint64 withdrawalCooldown_
    ) Ownable(owner_) {
        if (address(stakeToken_) == address(0)) revert ZeroAddress();
        if (bondPerIntent_ == 0 || minStake_ < bondPerIntent_) revert InvalidConfig();
        if (withdrawalCooldown_ == 0 || withdrawalCooldown_ > MAX_COOLDOWN) revert InvalidConfig();
        stakeToken = stakeToken_;
        minStake = minStake_;
        bondPerIntent = bondPerIntent_;
        withdrawalCooldown = withdrawalCooldown_;
    }

    // ------------------------------------------------------------------ admin

    /// @notice Binds the escrow once. Re-binding is impossible so bonds can't be redirected.
    function bindEscrow(address escrow_) external onlyOwner {
        if (escrow != address(0)) revert EscrowAlreadyBound();
        if (escrow_ == address(0)) revert ZeroAddress();
        escrow = escrow_;
        emit EscrowBound(escrow_);
    }

    // ------------------------------------------------------------------ solvers

    function register(uint128 amount) external nonReentrant {
        SolverInfo storage s = _solvers[msg.sender];
        if (s.registered) revert AlreadyRegistered();
        if (amount < minStake) revert StakeBelowMinimum(amount, minStake);
        s.registered = true;
        s.stake = amount;
        stakeToken.safeTransferFrom(msg.sender, address(this), amount);
        emit SolverRegistered(msg.sender, amount);
    }

    function addStake(uint128 amount) external nonReentrant {
        if (amount == 0) revert ZeroAmount();
        SolverInfo storage s = _solvers[msg.sender];
        if (!s.registered) revert NotRegistered();
        s.stake += amount;
        stakeToken.safeTransferFrom(msg.sender, address(this), amount);
        emit StakeAdded(msg.sender, amount, s.stake);
    }

    /// @notice Moves free (unlocked) stake into a cooling-down withdrawal. Each request restarts
    ///         the cooldown for the whole pending amount.
    function requestWithdrawal(uint128 amount) external {
        if (amount == 0) revert ZeroAmount();
        SolverInfo storage s = _solvers[msg.sender];
        if (!s.registered) revert NotRegistered();
        uint128 free = s.stake - s.locked;
        if (amount > free) revert InsufficientFreeStake(free, amount);
        s.stake -= amount;
        s.pendingWithdrawal += amount;
        // forge-lint: disable-next-line(unsafe-typecast) block.timestamp < 2^64 for ~5.8e11 years
        uint64 readyAt = uint64(block.timestamp) + withdrawalCooldown;
        s.withdrawableAt = readyAt;
        emit WithdrawalRequested(msg.sender, amount, readyAt);
    }

    function withdraw() external nonReentrant {
        SolverInfo storage s = _solvers[msg.sender];
        uint128 amount = s.pendingWithdrawal;
        if (amount == 0) revert NothingToWithdraw();
        if (block.timestamp < s.withdrawableAt) revert WithdrawalNotReady(s.withdrawableAt);
        s.pendingWithdrawal = 0;
        stakeToken.safeTransfer(msg.sender, amount);
        emit Withdrawn(msg.sender, amount);
    }

    // ------------------------------------------------------------------ escrow hooks

    /// @inheritdoc ISolverRegistry
    function lockBond(address solver, bytes32 intentId) external onlyEscrow {
        SolverInfo storage s = _solvers[solver];
        if (!s.registered) revert NotRegistered();
        if (s.stake < minStake) revert StakeBelowMinimum(s.stake, minStake);
        uint128 free = s.stake - s.locked;
        if (free < bondPerIntent) revert InsufficientFreeStake(free, bondPerIntent);
        if (bonds[intentId].solver != address(0)) revert BondExists(intentId);
        s.locked += bondPerIntent;
        bonds[intentId] = Bond({solver: solver, amount: bondPerIntent});
        emit BondLocked(solver, intentId, bondPerIntent);
    }

    /// @inheritdoc ISolverRegistry
    function releaseBond(bytes32 intentId)
        external
        onlyEscrow
        returns (address solver, uint256 amount)
    {
        Bond memory b = bonds[intentId];
        if (b.solver == address(0)) revert NoBond(intentId);
        delete bonds[intentId];
        SolverInfo storage s = _solvers[b.solver];
        s.locked -= b.amount;
        s.successfulFills += 1;
        emit BondReleased(b.solver, intentId, b.amount);
        return (b.solver, b.amount);
    }

    /// @inheritdoc ISolverRegistry
    function slash(bytes32 intentId, address recipient, SlashReason reason)
        external
        nonReentrant
        onlyEscrow
        returns (address solver, uint256 amount)
    {
        if (recipient == address(0)) revert ZeroAddress();
        Bond memory b = bonds[intentId];
        if (b.solver == address(0)) revert NoBond(intentId);
        delete bonds[intentId];
        SolverInfo storage s = _solvers[b.solver];
        s.locked -= b.amount;
        s.stake -= b.amount;
        s.slashes += 1;
        stakeToken.safeTransfer(recipient, b.amount);
        emit Slashed(b.solver, intentId, b.amount, recipient, reason);
        return (b.solver, b.amount);
    }

    // ------------------------------------------------------------------ views

    function solverInfo(address solver) external view returns (SolverInfo memory) {
        return _solvers[solver];
    }

    function freeStake(address solver) external view returns (uint256) {
        SolverInfo storage s = _solvers[solver];
        return s.stake - s.locked;
    }

    /// @notice True if `solver` can currently take on one more intent.
    function canClaim(address solver) external view returns (bool) {
        SolverInfo storage s = _solvers[solver];
        return s.registered && s.stake >= minStake && s.stake - s.locked >= bondPerIntent;
    }
}
