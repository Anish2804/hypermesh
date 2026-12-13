// SPDX-License-Identifier: MIT
pragma solidity 0.8.39;

import {Fill, Order} from "../../src/libraries/IntentTypes.sol";
import {BaseTest} from "../utils/BaseTest.sol";

/// @notice Records per-operation gas to snapshots/IntentEscrow.json (`forge test --mt test_gas`).
///         CI re-runs with FORGE_SNAPSHOT_CHECK=true so any change must be committed intentionally.
contract IntentGasTest is BaseTest {
    function test_gas_open() public {
        Order memory o = _defaultOrder();
        bytes memory sig = _signOrder(userPk, o);
        vm.prank(relayer);
        escrow.open(o, sig);
        vm.snapshotGasLastCall("IntentEscrow", "open (EIP-712 sig + allowance)");
    }

    function test_gas_openWithPermit2() public {
        Order memory o = _defaultOrder();
        bytes memory sig = _signPermit2(userPk, o, address(escrow));
        vm.prank(relayer);
        escrow.openWithPermit2(o, sig);
        vm.snapshotGasLastCall("IntentEscrow", "openWithPermit2 (single witness sig)");
    }

    function test_gas_claim() public {
        Order memory o = _defaultOrder();
        _open(o);
        vm.prank(solver);
        escrow.claim(o);
        vm.snapshotGasLastCall("IntentEscrow", "claim (locks bond)");
    }

    function test_gas_settle_3of5() public {
        Order memory o = _defaultOrder();
        bytes32 id = _openAndClaim(o);
        Fill memory f = _fill(id, o, solver);
        bytes[] memory sigs = _attest(f, THRESHOLD);
        escrow.settle(o, f, sigs);
        vm.snapshotGasLastCall("IntentEscrow", "settle (3-of-5 attestations)");
    }

    function test_gas_settle_5of5() public {
        Order memory o = _defaultOrder();
        bytes32 id = _openAndClaim(o);
        Fill memory f = _fill(id, o, solver);
        bytes[] memory sigs = _attest(f, N_ATTESTERS);
        escrow.settle(o, f, sigs);
        vm.snapshotGasLastCall("IntentEscrow", "settle (5-of-5 attestations)");
    }

    function test_gas_refund_unclaimed() public {
        Order memory o = _defaultOrder();
        _open(o);
        vm.warp(o.fillDeadline + 1);
        escrow.refund(o);
        vm.snapshotGasLastCall("IntentEscrow", "refund (unclaimed)");
    }

    function test_gas_refund_claimedSlash() public {
        Order memory o = _defaultOrder();
        _openAndClaim(o);
        vm.warp(o.fillDeadline + GRACE + 1);
        escrow.refund(o);
        vm.snapshotGasLastCall("IntentEscrow", "refund (claimed, slashes bond)");
    }

    function test_gas_cancel() public {
        Order memory o = _defaultOrder();
        _open(o);
        vm.prank(user);
        escrow.cancel(o);
        vm.snapshotGasLastCall("IntentEscrow", "cancel");
    }

    function test_gas_reportInvalidFill() public {
        Order memory o = _defaultOrder();
        bytes32 id = _openAndClaim(o);
        Fill memory f = _fill(id, o, solver);
        f.outputAmount -= 1;
        bytes[] memory sigs = _attest(f, THRESHOLD);
        escrow.reportInvalidFill(o, f, sigs);
        vm.snapshotGasLastCall("IntentEscrow", "reportInvalidFill (3-of-5, slashes bond)");
    }
}
