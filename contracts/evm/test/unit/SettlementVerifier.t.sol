// SPDX-License-Identifier: MIT
pragma solidity 0.8.39;

import {Ownable} from "@openzeppelin/contracts/access/Ownable.sol";
import {ECDSA} from "@openzeppelin/contracts/utils/cryptography/ECDSA.sol";

import {ISettlementVerifier} from "../../src/interfaces/ISettlementVerifier.sol";
import {Fill, Order} from "../../src/libraries/IntentTypes.sol";
import {SettlementVerifier} from "../../src/settlement/SettlementVerifier.sol";
import {BaseTest} from "../utils/BaseTest.sol";

contract SettlementVerifierTest is BaseTest {
    uint256 internal constant SECP256K1_N =
        0xFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFFEBAAEDCE6AF48A03BBFD25E8CD0364141;

    function _sampleFill() internal view returns (Fill memory) {
        Order memory o = _defaultOrder();
        return _fill(escrow.getIntentId(o), o, solver);
    }

    function test_constructor_validation() public {
        vm.expectRevert(ISettlementVerifier.InvalidDelay.selector);
        new SettlementVerifier(owner, attesters, THRESHOLD, 1 hours - 1);
        vm.expectRevert(ISettlementVerifier.InvalidDelay.selector);
        new SettlementVerifier(owner, attesters, THRESHOLD, 30 days + 1);
        // threshold must be a strict majority: 2 of 5 is a minority
        vm.expectRevert(ISettlementVerifier.InvalidCommittee.selector);
        new SettlementVerifier(owner, attesters, 2, ROTATION_DELAY);
        vm.expectRevert(ISettlementVerifier.InvalidCommittee.selector);
        new SettlementVerifier(owner, attesters, 6, ROTATION_DELAY);
        vm.expectRevert(ISettlementVerifier.InvalidCommittee.selector);
        new SettlementVerifier(owner, new address[](0), 1, ROTATION_DELAY);
    }

    function test_constructor_rejectsUnsortedDuplicateOrZeroSigners() public {
        address[] memory s = new address[](3);
        s[0] = attesters[1];
        s[1] = attesters[0];
        s[2] = attesters[2];
        vm.expectRevert(ISettlementVerifier.InvalidCommittee.selector);
        new SettlementVerifier(owner, s, 2, ROTATION_DELAY);
        s[0] = attesters[0];
        s[1] = attesters[0];
        vm.expectRevert(ISettlementVerifier.InvalidCommittee.selector);
        new SettlementVerifier(owner, s, 2, ROTATION_DELAY);
        s[0] = address(0);
        s[1] = attesters[1];
        vm.expectRevert(ISettlementVerifier.InvalidCommittee.selector);
        new SettlementVerifier(owner, s, 2, ROTATION_DELAY);
    }

    function test_constructor_rejectsMoreThan32Signers() public {
        _makeAttesters(33, "big");
        vm.expectRevert(ISettlementVerifier.InvalidCommittee.selector);
        new SettlementVerifier(owner, attesters, 17, ROTATION_DELAY);
    }

    function test_initialState() public view {
        assertEq(verifier.threshold(), THRESHOLD);
        assertEq(verifier.epoch(), 1);
        assertEq(verifier.signers().length, N_ATTESTERS);
        for (uint256 i = 0; i < N_ATTESTERS; ++i) {
            assertTrue(verifier.isSigner(attesters[i]));
        }
    }

    function test_verifyFill_returnsDigest() public view {
        Fill memory f = _sampleFill();
        bytes32 d = verifier.verifyFill(f, _attest(f, THRESHOLD));
        assertEq(d, verifier.fillDigest(f));
        assertEq(d, _toTypedDigest(verifier.domainSeparator(), _fillStructHash(f)));
    }

    function test_verifyFill_rejectsUnsortedSignatures() public {
        Fill memory f = _sampleFill();
        bytes[] memory sigs = _attest(f, THRESHOLD);
        (sigs[0], sigs[1]) = (sigs[1], sigs[0]);
        vm.expectRevert(ISettlementVerifier.SignersNotSorted.selector);
        verifier.verifyFill(f, sigs);
    }

    function test_verifyFill_rejectsNonMember() public {
        Fill memory f = _sampleFill();
        // a signer with an address above every member, so ordering passes and membership fails
        uint256 pk = 1;
        address a = vm.addr(pk);
        while (a <= attesters[N_ATTESTERS - 1]) {
            a = vm.addr(++pk);
        }
        uint256[] memory pks = new uint256[](3);
        pks[0] = attesterPks[0];
        pks[1] = attesterPks[1];
        pks[2] = pk;
        bytes[] memory sigs = _attestWith(f, pks, 3, verifier.domainSeparator());
        vm.expectRevert(abi.encodeWithSelector(ISettlementVerifier.UnknownSigner.selector, a));
        verifier.verifyFill(f, sigs);
    }

    function test_verifyFill_rejectsHighSMalleatedSignature() public {
        Fill memory f = _sampleFill();
        bytes32 digest = verifier.fillDigest(f);
        (uint8 v, bytes32 r, bytes32 s) = vm.sign(attesterPks[0], digest);
        // malleate: s' = n - s, v' = v ^ 1 (recovers the same address if accepted)
        bytes32 sHigh = bytes32(SECP256K1_N - uint256(s));
        uint8 vFlip = v == 27 ? 28 : 27;
        bytes[] memory sigs = _attest(f, THRESHOLD);
        sigs[0] = abi.encodePacked(r, sHigh, vFlip);
        vm.expectRevert(abi.encodeWithSelector(ECDSA.ECDSAInvalidSignatureS.selector, sHigh));
        verifier.verifyFill(f, sigs);
    }

    function test_verifyFill_rejectsWrongLengthSignature() public {
        Fill memory f = _sampleFill();
        bytes[] memory sigs = _attest(f, THRESHOLD);
        sigs[0] = hex"1234";
        vm.expectRevert(abi.encodeWithSelector(ECDSA.ECDSAInvalidSignatureLength.selector, 2));
        verifier.verifyFill(f, sigs);
    }

    function test_verifyFill_bindsEveryField() public {
        Fill memory f = _sampleFill();
        bytes[] memory sigs = _attest(f, THRESHOLD);
        Fill memory g;
        g = _sampleFill();
        g.outputAmount += 1;
        _expectInvalid(g, sigs);
        g = _sampleFill();
        g.destinationTxRef = bytes32(uint256(1));
        _expectInvalid(g, sigs);
        g = _sampleFill();
        g.solver = address(1);
        _expectInvalid(g, sigs);
        g = _sampleFill();
        g.fillTimestamp += 1;
        _expectInvalid(g, sigs);
        g = _sampleFill();
        g.escrow = address(2);
        _expectInvalid(g, sigs);
    }

    function _expectInvalid(Fill memory g, bytes[] memory sigs) internal {
        vm.expectRevert(); // recovered addresses differ → not sorted / unknown
        verifier.verifyFill(g, sigs);
    }

    // ------------------------------------------------------------------ rotation

    function test_rotation_timelockFlow() public {
        address[] memory oldSet = attesters;
        uint256[] memory oldPks = attesterPks;
        _makeAttesters(3, "next");
        address[] memory next = attesters;

        vm.expectRevert(
            abi.encodeWithSelector(Ownable.OwnableUnauthorizedAccount.selector, address(this))
        );
        verifier.proposeCommittee(next, 2);

        vm.prank(owner);
        verifier.proposeCommittee(next, 2);
        uint64 eta = uint64(block.timestamp) + ROTATION_DELAY;
        assertEq(verifier.pendingCommittee().eta, eta);

        vm.prank(owner);
        vm.expectRevert(ISettlementVerifier.PendingCommitteeExists.selector);
        verifier.proposeCommittee(next, 2);

        vm.expectRevert(
            abi.encodeWithSelector(ISettlementVerifier.TimelockNotElapsed.selector, eta)
        );
        verifier.executeCommittee();

        vm.warp(eta);
        verifier.executeCommittee(); // permissionless after the delay
        assertEq(verifier.epoch(), 2);
        assertEq(verifier.threshold(), 2);
        for (uint256 i = 0; i < oldSet.length; ++i) {
            assertFalse(verifier.isSigner(oldSet[i]));
        }

        // old committee's attestations no longer verify
        Fill memory f = _sampleFill();
        bytes[] memory oldSigs = _attestWith(f, oldPks, THRESHOLD, verifier.domainSeparator());
        vm.expectRevert();
        verifier.verifyFill(f, oldSigs);
        // new committee's do
        verifier.verifyFill(f, _attest(f, 2));
    }

    function test_rotation_cancel() public {
        vm.startPrank(owner);
        vm.expectRevert(ISettlementVerifier.NoPendingCommittee.selector);
        verifier.cancelCommittee();
        verifier.proposeCommittee(attesters, 4);
        vm.expectEmit(address(verifier));
        emit ISettlementVerifier.CommitteeCancelled(2);
        verifier.cancelCommittee();
        vm.stopPrank();
        vm.expectRevert(ISettlementVerifier.NoPendingCommittee.selector);
        verifier.executeCommittee();
    }

    function test_rotation_rejectsInvalidProposal() public {
        vm.prank(owner);
        vm.expectRevert(ISettlementVerifier.InvalidCommittee.selector);
        verifier.proposeCommittee(attesters, 1);
    }
}
