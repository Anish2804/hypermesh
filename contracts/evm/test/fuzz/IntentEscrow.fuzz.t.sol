// SPDX-License-Identifier: MIT
pragma solidity 0.8.39;

import {IIntentEscrow} from "../../src/interfaces/IIntentEscrow.sol";
import {ISettlementVerifier} from "../../src/interfaces/ISettlementVerifier.sol";
import {Fill, Order} from "../../src/libraries/IntentTypes.sol";
import {SettlementVerifier} from "../../src/settlement/SettlementVerifier.sol";
import {BaseTest} from "../utils/BaseTest.sol";

contract IntentEscrowFuzzTest is BaseTest {
    uint256 internal constant SECP256K1_N =
        0xFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFEBAAEDCE6AF48A03BBFD25E8CD0364141;

    /// Full happy path for any amount: user → escrow → solver, nothing created or lost.
    function testFuzz_openClaimSettle_conservesFunds(uint256 amount, uint64 extraOut) public {
        amount = bound(amount, 1, 1_000_000e6);
        Order memory o = _order(amount, 42);
        if (o.minOutputAmount == 0) o.minOutputAmount = 1;
        uint256 userBefore = usdc.balanceOf(user);
        uint256 solverBefore = usdc.balanceOf(solver);

        bytes32 id = _openAndClaim(o);
        Fill memory f = _fill(id, o, solver);
        f.outputAmount = uint64(
            bound(uint256(o.minOutputAmount) + extraOut, o.minOutputAmount, type(uint64).max)
        );
        escrow.settle(o, f, _attest(f, THRESHOLD));

        assertEq(usdc.balanceOf(user), userBefore - amount);
        assertEq(usdc.balanceOf(solver), solverBefore + amount);
        assertEq(usdc.balanceOf(address(escrow)), 0);
        assertEq(escrow.escrowedBalance(address(usdc)), 0);
    }

    /// Open succeeds iff the deadlines are in the accepted window.
    function testFuzz_openDeadlines(uint64 openOffset, uint64 fillOffset, bool openInPast) public {
        openOffset = uint64(bound(openOffset, 0, 30 days));
        fillOffset = uint64(bound(fillOffset, 0, 30 days));
        Order memory o = _defaultOrder();
        o.openDeadline = openInPast
            ? uint64(block.timestamp - 1 - (openOffset % 1 days))
            : uint64(block.timestamp + openOffset);
        o.fillDeadline = uint64(block.timestamp + fillOffset);

        bool openOk = !openInPast;
        bool fillOk = fillOffset > 0 && fillOffset <= 7 days && o.openDeadline <= o.fillDeadline;
        bytes memory sig = _signOrder(userPk, o);
        vm.prank(relayer);
        if (!openOk) {
            vm.expectRevert(
                abi.encodeWithSelector(IIntentEscrow.OpenDeadlinePassed.selector, o.openDeadline)
            );
        } else if (!fillOk) {
            vm.expectRevert(
                abi.encodeWithSelector(IIntentEscrow.InvalidFillDeadline.selector, o.fillDeadline)
            );
        }
        escrow.open(o, sig);
    }

    /// Unclaimed refunds are available strictly after fillDeadline, never before.
    function testFuzz_refundTiming_unclaimed(uint256 warpBy) public {
        Order memory o = _defaultOrder();
        bytes32 id = _open(o);
        warpBy = bound(warpBy, 0, 3 hours);
        vm.warp(block.timestamp + warpBy);
        if (block.timestamp <= o.fillDeadline) {
            vm.expectRevert(
                abi.encodeWithSelector(
                    IIntentEscrow.RefundNotYetAvailable.selector, o.fillDeadline + 1
                )
            );
            escrow.refund(o);
        } else {
            escrow.refund(o);
            assertEq(uint8(escrow.intentState(id).status), uint8(IIntentEscrow.Status.Refunded));
        }
    }

    /// Claimed refunds wait for fillDeadline + grace.
    function testFuzz_refundTiming_claimed(uint256 warpBy) public {
        Order memory o = _defaultOrder();
        _openAndClaim(o);
        warpBy = bound(warpBy, 0, 4 hours);
        vm.warp(block.timestamp + warpBy);
        uint64 availableAt = o.fillDeadline + GRACE + 1;
        if (block.timestamp < availableAt) {
            vm.expectRevert(
                abi.encodeWithSelector(IIntentEscrow.RefundNotYetAvailable.selector, availableAt)
            );
        }
        escrow.refund(o);
    }

    /// Settlement succeeds iff at least `threshold` distinct members sign (any subset).
    function testFuzz_attesterSubsets(uint8 mask) public {
        mask = uint8(bound(mask, 0, (1 << N_ATTESTERS) - 1));
        Order memory o = _defaultOrder();
        bytes32 id = _openAndClaim(o);
        Fill memory f = _fill(id, o, solver);

        uint256 k;
        for (uint256 i = 0; i < N_ATTESTERS; ++i) {
            if (mask & (1 << i) != 0) ++k;
        }
        uint256[] memory pks = new uint256[](k);
        uint256 j;
        for (uint256 i = 0; i < N_ATTESTERS; ++i) {
            if (mask & (1 << i) != 0) pks[j++] = attesterPks[i]; // ascending address order preserved
        }
        bytes[] memory sigs = _attestWith(f, pks, k, verifier.domainSeparator());
        if (k < THRESHOLD) {
            vm.expectRevert(
                abi.encodeWithSelector(
                    ISettlementVerifier.InsufficientSignatures.selector, k, THRESHOLD
                )
            );
        }
        escrow.settle(o, f, sigs);
    }

    /// No high-s signature is ever accepted (malleability).
    function testFuzz_highSRejected(uint256 which) public {
        which = bound(which, 0, THRESHOLD - 1);
        Order memory o = _defaultOrder();
        bytes32 id = _openAndClaim(o);
        Fill memory f = _fill(id, o, solver);
        bytes[] memory sigs = _attest(f, THRESHOLD);
        (uint8 v, bytes32 r, bytes32 s) = vm.sign(attesterPks[which], verifier.fillDigest(f));
        sigs[which] =
            abi.encodePacked(r, bytes32(SECP256K1_N - uint256(s)), v == 27 ? uint8(28) : uint8(27));
        vm.expectRevert();
        escrow.settle(o, f, sigs);
    }

    /// Changing any signed order field after signing invalidates the signature.
    function testFuzz_tamperedOrderRejected(uint8 field, uint64 delta) public {
        delta = uint64(bound(delta, 1, 1e6));
        field = uint8(bound(field, 0, 5));
        Order memory o = _defaultOrder();
        bytes memory sig = _signOrder(userPk, o);
        if (field == 0) o.inputAmount += delta;
        else if (field == 1) o.minOutputAmount -= uint64(bound(delta, 1, o.minOutputAmount - 1));
        else if (field == 2) o.recipient = bytes32(uint256(o.recipient) ^ delta);
        else if (field == 3) o.nonce += delta;
        else if (field == 4) o.fillDeadline -= uint64(bound(delta, 1, 30 minutes));
        else o.exclusiveSolver = address(uint160(delta));
        vm.prank(relayer);
        vm.expectRevert(IIntentEscrow.InvalidSignature.selector);
        escrow.open(o, sig);
    }

    /// The fill-terms boundary: exactly one of settle / reportInvalidFill succeeds for any fill.
    function testFuzz_fillTermsBoundary(uint64 outAmount, uint64 tsOffset, bool wrongRecipient)
        public
    {
        Order memory o = _defaultOrder();
        bytes32 id = _openAndClaim(o);
        Fill memory f = _fill(id, o, solver);
        f.outputAmount = outAmount;
        f.fillTimestamp = uint64(block.timestamp + bound(tsOffset, 0, 2 hours));
        if (wrongRecipient) f.recipient = keccak256("wrong");
        bytes[] memory sigs = _attest(f, THRESHOLD);

        bool valid =
            outAmount >= o.minOutputAmount && f.fillTimestamp <= o.fillDeadline && !wrongRecipient;
        if (valid) {
            vm.expectRevert(abi.encodeWithSelector(IIntentEscrow.FillMatchesOrder.selector, id));
            escrow.reportInvalidFill(o, f, sigs);
            escrow.settle(o, f, sigs);
            assertEq(uint8(escrow.intentState(id).status), uint8(IIntentEscrow.Status.Settled));
        } else {
            vm.expectRevert(abi.encodeWithSelector(IIntentEscrow.FillMismatch.selector, id));
            escrow.settle(o, f, sigs);
            escrow.reportInvalidFill(o, f, sigs);
            assertEq(uint8(escrow.intentState(id).status), uint8(IIntentEscrow.Status.Refunded));
        }
    }

    /// Committee validity: 1 ≤ n ≤ 32 and n/2 < t ≤ n.
    function testFuzz_committeeShape(uint8 n, uint8 t) public {
        n = uint8(bound(n, 1, 32));
        t = uint8(bound(t, 0, 33));
        _makeAttesters(n, "c");
        bool ok = t <= n && 2 * uint256(t) > n;
        if (!ok) vm.expectRevert(ISettlementVerifier.InvalidCommittee.selector);
        new SettlementVerifier(owner, attesters, t, ROTATION_DELAY);
    }
}
