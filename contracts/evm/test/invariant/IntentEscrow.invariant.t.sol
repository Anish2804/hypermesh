// SPDX-License-Identifier: MIT
pragma solidity 0.8.39;

import {console2} from "forge-std/console2.sol";

import {IIntentEscrow} from "../../src/interfaces/IIntentEscrow.sol";
import {SolverRegistry} from "../../src/solvers/SolverRegistry.sol";
import {BaseTest} from "../utils/BaseTest.sol";
import {IntentHandler} from "./IntentHandler.sol";

/// @notice Protocol invariants for the EVM intent core (docs/specs/invariants.md).
contract IntentEscrowInvariantTest is BaseTest {
    IntentHandler internal handler;
    address[] internal invSolvers;

    function setUp() public override {
        super.setUp();
        for (uint256 i = 0; i < 3; ++i) {
            address s = makeAddr(string.concat("inv-solver", vm.toString(i)));
            _registerSolver(s, MIN_STAKE * 2);
            invSolvers.push(s);
        }
        invSolvers.push(solver);
        handler = new IntentHandler(
            escrow, registry, verifier, permit2, usdc, attesterPks, THRESHOLD, GRACE, invSolvers
        );
        targetContract(address(handler));
    }

    /// INV-1 Escrow solvency: the escrow holds exactly the sum of non-terminal intents.
    function invariant_escrowSolvency() public view {
        uint256 bal = usdc.balanceOf(address(escrow));
        assertEq(
            escrow.escrowedBalance(address(usdc)), handler.ghostOpenSum(), "accounting != ghost"
        );
        assertEq(bal, handler.ghostOpenSum(), "balance != open sum");
    }

    /// INV-2 Settle-at-most-once / single terminal state; status matches transitions.
    function invariant_singleTerminalState() public view {
        uint256 n = handler.idsLength();
        for (uint256 i = 0; i < n; ++i) {
            bytes32 id = handler.ids(i);
            uint256 t = handler.terminalTransitions(id);
            assertLe(t, 1, "intent reached a terminal state twice");
            assertLe(handler.settledCount(id), 1, "intent settled twice");
            IIntentEscrow.Status st = escrow.intentState(id).status;
            bool terminal = st == IIntentEscrow.Status.Settled
                || st == IIntentEscrow.Status.Refunded || st == IIntentEscrow.Status.Cancelled;
            assertEq(terminal ? 1 : 0, t, "status/transition mismatch");
        }
    }

    /// INV-3 Refund only after the deadline (+ grace when claimed).
    function invariant_noEarlyRefund() public view {
        assertFalse(handler.refundedTooEarly(), "refund before deadline");
    }

    /// INV-4 Attestation replay across intents, below-threshold settlement and unbonded claims never succeed.
    function invariant_noReplayForgeryOrUnbondedClaim() public view {
        assertFalse(handler.replaySucceeded(), "attestation replayed across intents");
        assertFalse(handler.forgedSettleSucceeded(), "settled below threshold");
        assertFalse(handler.unbondedClaimSucceeded(), "unbonded solver claimed");
    }

    /// INV-5 Bond conservation: registry balance = Σ(stake + pending); locked ≤ stake; Σ locked = active bonds.
    function invariant_bondConservation() public view {
        uint256 totalHeld;
        uint256 totalLocked;
        for (uint256 i = 0; i < invSolvers.length; ++i) {
            SolverRegistry.SolverInfo memory s = registry.solverInfo(invSolvers[i]);
            assertLe(s.locked, s.stake, "locked > stake");
            totalHeld += uint256(s.stake) + s.pendingWithdrawal;
            totalLocked += s.locked;
        }
        assertEq(usdc.balanceOf(address(registry)), totalHeld, "registry balance != stakes");

        uint256 activeBonds;
        uint256 n = handler.idsLength();
        for (uint256 i = 0; i < n; ++i) {
            if (escrow.intentState(handler.ids(i)).status == IIntentEscrow.Status.Claimed) {
                ++activeBonds;
            }
        }
        assertEq(totalLocked, activeBonds * BOND, "locked != active bonds");
    }

    /// INV-6 No fund creation or loss: every token minted is held by a known party.
    function invariant_noFundCreation() public view {
        uint256 sum = usdc.balanceOf(address(escrow)) + usdc.balanceOf(address(registry))
            + usdc.balanceOf(user) + usdc.balanceOf(relayer) + usdc.balanceOf(address(handler));
        for (uint256 i = 0; i < handler.usersLength(); ++i) {
            sum += usdc.balanceOf(handler.users(i));
        }
        for (uint256 i = 0; i < invSolvers.length; ++i) {
            sum += usdc.balanceOf(invSolvers[i]);
        }
        sum += usdc.balanceOf(vm.addr(uint256(keccak256(abi.encodePacked("unbonded-solver")))));
        assertEq(sum, usdc.totalSupply(), "tokens appeared or vanished");
    }

    function afterInvariant() external view {
        console2.log("handler calls", handler.calls(), "intents", handler.idsLength());
        console2.log("open", handler.actionCount("open"), "claim", handler.actionCount("claim"));
        console2.log(
            "settle", handler.actionCount("settle"), "refund", handler.actionCount("refund")
        );
    }
}
