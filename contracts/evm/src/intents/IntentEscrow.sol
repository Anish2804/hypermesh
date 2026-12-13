// SPDX-License-Identifier: MIT
pragma solidity 0.8.39;

import {Ownable, Ownable2Step} from "@openzeppelin/contracts/access/Ownable2Step.sol";
import {IERC20} from "@openzeppelin/contracts/token/ERC20/IERC20.sol";
import {SafeERC20} from "@openzeppelin/contracts/token/ERC20/utils/SafeERC20.sol";
import {Pausable} from "@openzeppelin/contracts/utils/Pausable.sol";
import {ReentrancyGuardTransient} from "@openzeppelin/contracts/utils/ReentrancyGuardTransient.sol";
import {EIP712} from "@openzeppelin/contracts/utils/cryptography/EIP712.sol";
import {SignatureChecker} from "@openzeppelin/contracts/utils/cryptography/SignatureChecker.sol";
import {ISignatureTransfer} from "permit2/src/interfaces/ISignatureTransfer.sol";

import {IIntentEscrow} from "../interfaces/IIntentEscrow.sol";
import {ISettlementVerifier} from "../interfaces/ISettlementVerifier.sol";
import {ISolverRegistry} from "../interfaces/ISolverRegistry.sol";
import {Fill, IntentTypes, Order} from "../libraries/IntentTypes.sol";

/// @title IntentEscrow
/// @notice Escrows a user's input tokens for a signed cross-chain intent and releases them only
///         against a committee-attested destination fill. Lifecycle (docs/specs/intent-lifecycle.md):
///
///           open ──claim──▶ Claimed ──settle (valid attested fill)──▶ Settled
///            │                 ├──reportInvalidFill (attested bad fill)──▶ Refunded + solver slashed
///            │                 └──refund (after fillDeadline + grace)────▶ Refunded + solver slashed
///            ├──cancel (user, before any claim)───────────────────────────▶ Cancelled
///            └──refund (after fillDeadline, never claimed)────────────────▶ Refunded
///
/// @dev Intent id = EIP-712 digest of the order under this contract's domain (chainId + address),
///      so ids are unique per chain and escrow. Only the status and solver are stored; callers
///      pass the full order (emitted in IntentOpened) and the contract re-derives the id.
///      Every intent reaches exactly one terminal state, and funds move only on that transition.
///      Pausing blocks new opens and claims only; settle, refund, cancel and reports always work.
contract IntentEscrow is IIntentEscrow, EIP712, Ownable2Step, Pausable, ReentrancyGuardTransient {
    using SafeERC20 for IERC20;
    using IntentTypes for Order;

    struct IntentState {
        Status status;
        address solver;
    }

    /// Longest allowed time between opening an intent and its fill deadline.
    uint64 public constant MAX_FILL_WINDOW = 7 days;
    uint64 public constant MIN_SETTLEMENT_GRACE = 10 minutes;
    uint64 public constant MAX_SETTLEMENT_GRACE = 7 days;

    ISettlementVerifier public immutable verifier;
    ISolverRegistry public immutable registry;
    ISignatureTransfer public immutable permit2;
    /// Extra time after fillDeadline during which a claimed intent can still be settled with an
    /// attested in-time fill, so a timely solver can't lose the race to a refund.
    uint64 public immutable settlementGrace;

    mapping(bytes32 intentId => IntentState) internal _intents;
    /// Unordered nonces: user => word index => bitmap.
    mapping(address user => mapping(uint256 word => uint256 bitmap)) public nonceBitmap;
    /// Sum of input amounts of non-terminal intents, per token (solvency accounting).
    mapping(address token => uint256 amount) public escrowedBalance;
    mapping(address token => bool) public allowedInputToken;
    mapping(uint64 domain => bool) public supportedDomain;

    constructor(
        address owner_,
        ISettlementVerifier verifier_,
        ISolverRegistry registry_,
        ISignatureTransfer permit2_,
        uint64 settlementGrace_
    ) EIP712("HyperMesh IntentEscrow", "1") Ownable(owner_) {
        if (
            address(verifier_) == address(0) || address(registry_) == address(0)
                || address(permit2_) == address(0)
        ) {
            revert ZeroAddress();
        }
        if (settlementGrace_ < MIN_SETTLEMENT_GRACE || settlementGrace_ > MAX_SETTLEMENT_GRACE) {
            revert InvalidConfig();
        }
        verifier = verifier_;
        registry = registry_;
        permit2 = permit2_;
        settlementGrace = settlementGrace_;
    }

    // ================================================================== open

    /// @notice Opens an intent funded by an ERC-20 allowance from `order.user` to this escrow.
    /// @param signature EIP-712 signature by `order.user` over the order (EOA or ERC-1271).
    ///        Ignored when `msg.sender == order.user` (on-chain order).
    function open(Order calldata order, bytes calldata signature)
        external
        nonReentrant
        whenNotPaused
        returns (bytes32 intentId)
    {
        intentId = _prepareOpen(order);
        if (
            msg.sender != order.user
                && !SignatureChecker.isValidSignatureNowCalldata(order.user, intentId, signature)
        ) {
            revert InvalidSignature();
        }
        emit IntentOpened(intentId, order.user, order, false);
        _receive(order, false, signature); // signature unused on the allowance path
    }

    /// @notice Opens an intent with a single Permit2 SignatureTransfer signature whose witness is
    ///         the order struct hash, so one signature both authorizes the transfer and binds the
    ///         order. Permit2's domain binds chainId; the permit binds this escrow as spender.
    function openWithPermit2(Order calldata order, bytes calldata permit2Signature)
        external
        nonReentrant
        whenNotPaused
        returns (bytes32 intentId)
    {
        intentId = _prepareOpen(order);
        emit IntentOpened(intentId, order.user, order, true);
        _receive(order, true, permit2Signature);
    }

    /// @notice Lets a user kill a signed order that hasn't been opened yet.
    function invalidateNonce(uint256 nonce) external {
        _useNonce(msg.sender, nonce);
        emit NonceInvalidated(msg.sender, nonce);
    }

    // ================================================================== solver flow

    /// @notice A registered solver accepts the intent and locks a bond. Exactly one solver per intent.
    function claim(Order calldata order)
        external
        nonReentrant
        whenNotPaused
        returns (bytes32 intentId)
    {
        intentId = _intentId(order);
        IntentState storage s = _intents[intentId];
        if (s.status != Status.Open) revert InvalidStatus(intentId, s.status);
        if (block.timestamp > order.fillDeadline) revert FillDeadlinePassed(order.fillDeadline);
        if (order.exclusiveSolver != address(0) && msg.sender != order.exclusiveSolver) {
            revert NotExclusiveSolver(order.exclusiveSolver);
        }
        s.status = Status.Claimed;
        s.solver = msg.sender;
        emit IntentClaimed(intentId, msg.sender);
        registry.lockBond(msg.sender, intentId); // reverts if not registered / insufficient free stake
    }

    /// @notice Releases the escrow to the claiming solver against a committee-attested fill that
    ///         satisfies every order term. Callable by anyone (relayer); funds always go to the solver.
    function settle(Order calldata order, Fill calldata fill, bytes[] calldata signatures)
        external
        nonReentrant
    {
        bytes32 intentId = _intentId(order);
        IntentState storage s = _intents[intentId];
        if (s.status != Status.Claimed) revert InvalidStatus(intentId, s.status);
        address solver = s.solver;
        _checkAttestationTarget(intentId, fill, solver);
        if (!_termsSatisfied(order, fill)) revert FillMismatch(intentId);
        bytes32 attestation = verifier.verifyFill(fill, signatures); // reverts unless M-of-N valid

        s.status = Status.Settled;
        escrowedBalance[order.inputToken] -= order.inputAmount;
        emit IntentSettled(intentId, solver, fill.destinationTxRef, fill.outputAmount, attestation);
        (address bonded, uint256 bond) = registry.releaseBond(intentId);
        assert(bonded == solver && bond != 0); // the bond was locked for this solver in claim()
        IERC20(order.inputToken).safeTransfer(solver, order.inputAmount);
    }

    /// @notice Refunds the user and slashes the solver when the committee attests a fill by the
    ///         claiming solver that violates the order (wrong domain/token/recipient, too little
    ///         output, or after fillDeadline). Objective: the attested fill itself is the evidence.
    function reportInvalidFill(
        Order calldata order,
        Fill calldata fill,
        bytes[] calldata signatures
    ) external nonReentrant {
        bytes32 intentId = _intentId(order);
        IntentState storage s = _intents[intentId];
        if (s.status != Status.Claimed) revert InvalidStatus(intentId, s.status);
        address solver = s.solver;
        _checkAttestationTarget(intentId, fill, solver);
        if (_termsSatisfied(order, fill)) revert FillMatchesOrder(intentId);
        bytes32 attestation = verifier.verifyFill(fill, signatures); // reverts unless M-of-N valid

        s.status = Status.Refunded;
        escrowedBalance[order.inputToken] -= order.inputAmount;
        emit InvalidFillReported(intentId, solver, fill.destinationTxRef, attestation);
        emit IntentRefunded(intentId, order.user, true);
        (address slashed, uint256 bond) =
            registry.slash(intentId, order.user, ISolverRegistry.SlashReason.InvalidFill);
        assert(slashed == solver && bond != 0);
        IERC20(order.inputToken).safeTransfer(order.user, order.inputAmount);
    }

    // ================================================================== user exits

    /// @notice Returns the escrow to the user after the deadline. Unclaimed: after fillDeadline.
    ///         Claimed: after fillDeadline + settlementGrace, and the solver's bond is slashed to
    ///         the user. Callable by anyone; funds always go to `order.user`.
    function refund(Order calldata order) external nonReentrant {
        bytes32 intentId = _intentId(order);
        IntentState storage s = _intents[intentId];
        Status status = s.status;
        if (status == Status.Open) {
            if (block.timestamp <= order.fillDeadline) {
                revert RefundNotYetAvailable(order.fillDeadline + 1);
            }
        } else if (status == Status.Claimed) {
            uint64 availableAt = order.fillDeadline + settlementGrace + 1;
            if (block.timestamp < availableAt) revert RefundNotYetAvailable(availableAt);
        } else {
            revert InvalidStatus(intentId, status);
        }

        s.status = Status.Refunded;
        escrowedBalance[order.inputToken] -= order.inputAmount;
        bool slash = status == Status.Claimed;
        emit IntentRefunded(intentId, order.user, slash);
        if (slash) {
            (address slashed, uint256 bond) =
                registry.slash(intentId, order.user, ISolverRegistry.SlashReason.FailedToFill);
            assert(slashed == s.solver && bond != 0);
        }
        IERC20(order.inputToken).safeTransfer(order.user, order.inputAmount);
    }

    /// @notice The user cancels an intent no solver has claimed yet. Once claimed, a solver may
    ///         already be filling on the destination, so only settle/refund remain (ADR-0016).
    function cancel(Order calldata order) external nonReentrant {
        if (msg.sender != order.user) revert NotUser();
        bytes32 intentId = _intentId(order);
        IntentState storage s = _intents[intentId];
        if (s.status != Status.Open) revert InvalidStatus(intentId, s.status);
        s.status = Status.Cancelled;
        escrowedBalance[order.inputToken] -= order.inputAmount;
        emit IntentCancelled(intentId, order.user);
        IERC20(order.inputToken).safeTransfer(order.user, order.inputAmount);
    }

    // ================================================================== admin

    function setInputToken(address token, bool allowed) external onlyOwner {
        if (token == address(0)) revert ZeroAddress();
        allowedInputToken[token] = allowed;
        emit InputTokenSet(token, allowed);
    }

    function setDestinationDomain(uint64 domain, bool supported) external onlyOwner {
        supportedDomain[domain] = supported;
        emit DestinationDomainSet(domain, supported);
    }

    function pause() external onlyOwner {
        _pause();
    }

    function unpause() external onlyOwner {
        _unpause();
    }

    // ================================================================== views

    function getIntentId(Order calldata order) external view returns (bytes32) {
        return _intentId(order);
    }

    function intentState(bytes32 id) external view returns (IntentState memory) {
        return _intents[id];
    }

    function isNonceUsed(address user, uint256 nonce) public view returns (bool) {
        return nonceBitmap[user][nonce >> 8] & (uint256(1) << (nonce & 0xff)) != 0;
    }

    function domainSeparator() external view returns (bytes32) {
        return _domainSeparatorV4();
    }

    // ================================================================== internal

    function _intentId(Order calldata order) internal view returns (bytes32) {
        return _hashTypedDataV4(order.hash());
    }

    /// @dev Validates the order, consumes the nonce and records the intent as Open.
    function _prepareOpen(Order calldata order) internal returns (bytes32 id) {
        if (
            order.user == address(0) || order.recipient == bytes32(0)
                || order.outputToken == bytes32(0)
        ) {
            revert ZeroAddress();
        }
        if (order.inputAmount == 0 || order.minOutputAmount == 0) revert ZeroAmount();
        if (!allowedInputToken[order.inputToken]) revert TokenNotAllowed(order.inputToken);
        if (!supportedDomain[order.destinationDomain]) {
            revert DomainNotSupported(order.destinationDomain);
        }
        if (block.timestamp > order.openDeadline) revert OpenDeadlinePassed(order.openDeadline);
        if (
            order.fillDeadline <= block.timestamp
                || order.fillDeadline > block.timestamp + MAX_FILL_WINDOW
                || order.openDeadline > order.fillDeadline
        ) revert InvalidFillDeadline(order.fillDeadline);

        id = _intentId(order);
        // A fresh nonce guarantees a fresh id: the nonce is part of the signed order.
        _useNonce(order.user, order.nonce);
        _intents[id].status = Status.Open;
        escrowedBalance[order.inputToken] += order.inputAmount;
    }

    /// @dev Pulls exactly `inputAmount`; rejects fee-on-transfer / rebasing behaviour.
    function _receive(Order calldata order, bool viaPermit2, bytes calldata permit2Signature)
        internal
    {
        IERC20 token = IERC20(order.inputToken);
        uint256 before = token.balanceOf(address(this));
        if (viaPermit2) {
            permit2.permitWitnessTransferFrom(
                ISignatureTransfer.PermitTransferFrom({
                    permitted: ISignatureTransfer.TokenPermissions({
                        token: order.inputToken, amount: order.inputAmount
                    }),
                    nonce: order.nonce,
                    deadline: order.openDeadline
                }),
                ISignatureTransfer.SignatureTransferDetails({
                    to: address(this), requestedAmount: order.inputAmount
                }),
                order.user,
                order.hash(),
                IntentTypes.PERMIT2_WITNESS_TYPE_STRING,
                permit2Signature
            );
        } else {
            // `from` is the order's user, authorized by their EIP-712 order signature (or msg.sender).
            // forge-lint: disable-start(arbitrary-send-erc20)
            // slither-disable-next-line arbitrary-send-erc20 (triage: docs/security/slither-triage.md S-1)
            token.safeTransferFrom(order.user, address(this), order.inputAmount);
            // forge-lint: disable-end(arbitrary-send-erc20)
        }
        uint256 received = token.balanceOf(address(this)) - before;
        if (received != order.inputAmount) {
            revert UnexpectedTransferAmount(order.inputAmount, received);
        }
    }

    function _useNonce(address user, uint256 nonce) internal {
        uint256 bit = uint256(1) << (nonce & 0xff);
        uint256 flipped = nonceBitmap[user][nonce >> 8] ^= bit;
        if (flipped & bit == 0) revert NonceAlreadyUsed(user, nonce);
    }

    /// @dev The attestation must be about this intent, in this escrow, by the claiming solver.
    function _checkAttestationTarget(bytes32 id, Fill calldata fill, address solver) internal view {
        if (fill.intentId != id || fill.escrow != address(this)) revert FillMismatch(id);
        if (fill.solver != solver) revert WrongSolver(solver, fill.solver);
    }

    function _termsSatisfied(Order calldata order, Fill calldata fill)
        internal
        pure
        returns (bool)
    {
        return fill.destinationDomain == order.destinationDomain
            && fill.outputToken == order.outputToken && fill.recipient == order.recipient
            && fill.outputAmount >= order.minOutputAmount
            && fill.fillTimestamp <= order.fillDeadline;
    }
}
