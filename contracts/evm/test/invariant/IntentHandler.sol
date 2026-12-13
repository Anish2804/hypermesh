// SPDX-License-Identifier: MIT
pragma solidity 0.8.39;

import {Test} from "forge-std/Test.sol";
import {ISignatureTransfer} from "permit2/src/interfaces/ISignatureTransfer.sol";

import {IntentEscrow} from "../../src/intents/IntentEscrow.sol";
import {IIntentEscrow} from "../../src/interfaces/IIntentEscrow.sol";
import {Fill, IntentTypes, Order} from "../../src/libraries/IntentTypes.sol";
import {MockERC20} from "../../src/mocks/MockERC20.sol";
import {SettlementVerifier} from "../../src/settlement/SettlementVerifier.sol";
import {SolverRegistry} from "../../src/solvers/SolverRegistry.sol";

/// @notice Drives random intent lifecycles and records ghost state for the invariants.
/// @dev Every action uses try/catch: an unexpected *success* is what the invariants catch
///      (ghost flags), while expected reverts are simply skipped.
contract IntentHandler is Test {
    IntentEscrow internal escrow;
    SolverRegistry internal registry;
    SettlementVerifier internal verifier;
    ISignatureTransfer internal permit2;
    MockERC20 internal usdc;

    uint256[] internal attesterPks;
    uint8 internal threshold;
    uint64 internal grace;

    address[] public users;
    uint256[] internal userPks;
    address[] public solvers;

    Order[] internal orders;
    bytes32[] public ids;

    // ------------------------------------------------------------------ ghosts
    uint256 public currentTime;
    uint256 public ghostOpenSum; // Σ inputAmount over Open/Claimed intents
    mapping(bytes32 => uint256) public terminalTransitions;
    mapping(bytes32 => uint256) public settledCount;
    bool public refundedTooEarly;
    bool public replaySucceeded;
    bool public forgedSettleSucceeded;
    bool public unbondedClaimSucceeded;
    uint256 public calls;

    // per-action counters (reported at the end of a run)
    mapping(bytes32 => uint256) public actionCount;

    constructor(
        IntentEscrow escrow_,
        SolverRegistry registry_,
        SettlementVerifier verifier_,
        ISignatureTransfer permit2_,
        MockERC20 usdc_,
        uint256[] memory attesterPks_,
        uint8 threshold_,
        uint64 grace_,
        address[] memory solvers_
    ) {
        escrow = escrow_;
        registry = registry_;
        verifier = verifier_;
        permit2 = permit2_;
        usdc = usdc_;
        attesterPks = attesterPks_;
        threshold = threshold_;
        grace = grace_;
        solvers = solvers_;
        currentTime = block.timestamp;
        for (uint256 i = 0; i < 3; ++i) {
            (address u, uint256 pk) = makeAddrAndKey(string.concat("inv-user", vm.toString(i)));
            users.push(u);
            userPks.push(pk);
        }
    }

    modifier step(bytes32 name) {
        vm.warp(currentTime);
        ++calls;
        ++actionCount[name];
        _;
    }

    function usersLength() external view returns (uint256) {
        return users.length;
    }

    function idsLength() external view returns (uint256) {
        return ids.length;
    }

    function orderAt(uint256 i) external view returns (Order memory) {
        return orders[i];
    }

    // ================================================================== actions

    function warp(uint256 dt) external step("warp") {
        currentTime += bound(dt, 1, 2 hours);
    }

    function open(
        uint256 userSeed,
        uint256 amount,
        uint256 nonce,
        bool viaPermit2,
        uint256 fillWindow
    ) external step("open") {
        uint256 ui = userSeed % users.length;
        amount = bound(amount, 1, 100_000e6);
        Order memory o = Order({
            user: users[ui],
            inputToken: address(usdc),
            inputAmount: amount,
            destinationDomain: 1002,
            outputToken: keccak256("out"),
            minOutputAmount: uint64(amount),
            recipient: keccak256(abi.encode("recipient", ui)),
            exclusiveSolver: address(0),
            nonce: nonce,
            openDeadline: uint64(block.timestamp + 10 minutes),
            fillDeadline: uint64(block.timestamp + bound(fillWindow, 1 minutes, 6 hours))
        });
        usdc.mint(o.user, amount);
        bytes32 id;
        if (viaPermit2) {
            vm.prank(o.user);
            usdc.approve(address(permit2), amount);
            bytes memory sig = _signPermit2(userPks[ui], o);
            try escrow.openWithPermit2(o, sig) returns (bytes32 r) {
                id = r;
            } catch {
                return;
            }
        } else {
            vm.prank(o.user);
            usdc.approve(address(escrow), amount);
            bytes memory sig = _signOrder(userPks[ui], o);
            try escrow.open(o, sig) returns (bytes32 r) {
                id = r;
            } catch {
                return;
            }
        }
        orders.push(o);
        ids.push(id);
        ghostOpenSum += amount;
    }

    function claim(uint256 idx, uint256 solverSeed) external step("claim") {
        if (ids.length == 0) return;
        idx = idx % ids.length;
        address s = solvers[solverSeed % solvers.length];
        vm.prank(s);
        try escrow.claim(orders[idx]) {} catch {}
    }

    function claimUnbonded(uint256 idx) external step("claimUnbonded") {
        if (ids.length == 0) return;
        idx = idx % ids.length;
        vm.prank(makeAddr("unbonded-solver"));
        try escrow.claim(orders[idx]) {
            unbondedClaimSucceeded = true;
        } catch {}
    }

    function settle(uint256 idx, uint64 extraOut) external step("settle") {
        if (ids.length == 0) return;
        idx = idx % ids.length;
        Order memory o = orders[idx];
        IntentEscrow.IntentState memory st = escrow.intentState(ids[idx]);
        if (st.status != IIntentEscrow.Status.Claimed) return;
        Fill memory f = _fillFor(idx, st.solver);
        f.outputAmount = uint64(
            bound(uint256(o.minOutputAmount) + extraOut, o.minOutputAmount, type(uint64).max)
        );
        f.fillTimestamp = uint64(bound(block.timestamp, 0, o.fillDeadline));
        try escrow.settle(o, f, _attest(f, threshold)) {
            ghostOpenSum -= o.inputAmount;
            ++terminalTransitions[ids[idx]];
            ++settledCount[ids[idx]];
        } catch {}
    }

    function settleForged(uint256 idx) external step("settleForged") {
        // below-threshold attestation for a claimed intent must never settle
        if (ids.length == 0) return;
        idx = idx % ids.length;
        IntentEscrow.IntentState memory st = escrow.intentState(ids[idx]);
        Fill memory f = _fillFor(idx, st.solver);
        try escrow.settle(orders[idx], f, _attest(f, threshold - 1)) {
            forgedSettleSucceeded = true;
        } catch {}
    }

    function replayAttestation(uint256 a, uint256 b) external step("replay") {
        // an attestation for intent A must never settle intent B
        if (ids.length < 2) return;
        a = a % ids.length;
        b = b % ids.length;
        if (a == b) return;
        IntentEscrow.IntentState memory stA = escrow.intentState(ids[a]);
        Fill memory fA = _fillFor(a, stA.solver);
        try escrow.settle(orders[b], fA, _attest(fA, threshold)) {
            replaySucceeded = true;
        } catch {}
    }

    function reportInvalid(uint256 idx) external step("reportInvalid") {
        if (ids.length == 0) return;
        idx = idx % ids.length;
        Order memory o = orders[idx];
        IntentEscrow.IntentState memory st = escrow.intentState(ids[idx]);
        if (st.status != IIntentEscrow.Status.Claimed) return;
        Fill memory f = _fillFor(idx, st.solver);
        f.outputAmount = o.minOutputAmount - 1; // underfilled
        try escrow.reportInvalidFill(o, f, _attest(f, threshold)) {
            ghostOpenSum -= o.inputAmount;
            ++terminalTransitions[ids[idx]];
        } catch {}
    }

    function refund(uint256 idx) external step("refund") {
        if (ids.length == 0) return;
        idx = idx % ids.length;
        Order memory o = orders[idx];
        IIntentEscrow.Status before = escrow.intentState(ids[idx]).status;
        try escrow.refund(o) {
            uint256 earliest = before == IIntentEscrow.Status.Claimed
                ? o.fillDeadline + grace + 1
                : o.fillDeadline + 1;
            if (block.timestamp < earliest) refundedTooEarly = true;
            ghostOpenSum -= o.inputAmount;
            ++terminalTransitions[ids[idx]];
        } catch {}
    }

    function cancel(uint256 idx) external step("cancel") {
        if (ids.length == 0) return;
        idx = idx % ids.length;
        Order memory o = orders[idx];
        vm.prank(o.user);
        try escrow.cancel(o) {
            ghostOpenSum -= o.inputAmount;
            ++terminalTransitions[ids[idx]];
        } catch {}
    }

    function solverWithdraw(uint256 solverSeed, uint128 amount) external step("solverWithdraw") {
        address s = solvers[solverSeed % solvers.length];
        amount = uint128(bound(amount, 1, 500e6));
        vm.startPrank(s);
        try registry.requestWithdrawal(amount) {} catch {}
        try registry.withdraw() {} catch {}
        vm.stopPrank();
    }

    function solverTopUp(uint256 solverSeed, uint128 amount) external step("solverTopUp") {
        address s = solvers[solverSeed % solvers.length];
        amount = uint128(bound(amount, 1, 500e6));
        usdc.mint(s, amount);
        vm.prank(s);
        try registry.addStake(amount) {} catch {}
    }

    // ================================================================== signing helpers

    function _fillFor(uint256 idx, address by) internal view returns (Fill memory) {
        Order memory o = orders[idx];
        return Fill({
            intentId: ids[idx],
            escrow: address(escrow),
            destinationDomain: o.destinationDomain,
            destinationTxRef: keccak256(abi.encode("tx", ids[idx])),
            outputToken: o.outputToken,
            outputAmount: o.minOutputAmount,
            recipient: o.recipient,
            solver: by,
            fillTimestamp: uint64(block.timestamp)
        });
    }

    function _digest(bytes32 domain, bytes32 structHash) internal pure returns (bytes32) {
        return keccak256(abi.encodePacked("\x19\x01", domain, structHash));
    }

    function _orderHash(Order memory o) internal pure returns (bytes32) {
        return keccak256(
            abi.encode(
                IntentTypes.ORDER_TYPEHASH,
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

    function _signOrder(uint256 pk, Order memory o) internal view returns (bytes memory) {
        (uint8 v, bytes32 r, bytes32 s) =
            vm.sign(pk, _digest(escrow.domainSeparator(), _orderHash(o)));
        return abi.encodePacked(r, s, v);
    }

    function _signPermit2(uint256 pk, Order memory o) internal view returns (bytes memory) {
        bytes32 typehash = keccak256(
            abi.encodePacked(
                "PermitWitnessTransferFrom(TokenPermissions permitted,address spender,uint256 nonce,uint256 deadline,",
                IntentTypes.PERMIT2_WITNESS_TYPE_STRING
            )
        );
        bytes32 structHash = keccak256(
            abi.encode(
                typehash,
                keccak256(
                    abi.encode(
                        keccak256("TokenPermissions(address token,uint256 amount)"),
                        o.inputToken,
                        o.inputAmount
                    )
                ),
                address(escrow),
                o.nonce,
                uint256(o.openDeadline),
                _orderHash(o)
            )
        );
        (uint8 v, bytes32 r, bytes32 s) =
            vm.sign(pk, _digest(permit2.DOMAIN_SEPARATOR(), structHash));
        return abi.encodePacked(r, s, v);
    }

    function _attest(Fill memory f, uint256 k) internal view returns (bytes[] memory sigs) {
        bytes32 structHash = keccak256(
            abi.encode(
                IntentTypes.FILL_TYPEHASH,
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
        bytes32 d = _digest(verifier.domainSeparator(), structHash);
        sigs = new bytes[](k);
        for (uint256 i = 0; i < k; ++i) {
            (uint8 v, bytes32 r, bytes32 s) = vm.sign(attesterPks[i], d);
            sigs[i] = abi.encodePacked(r, s, v);
        }
    }
}
