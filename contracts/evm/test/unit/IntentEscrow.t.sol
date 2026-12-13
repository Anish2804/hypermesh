// SPDX-License-Identifier: MIT
pragma solidity 0.8.39;

import {Ownable} from "@openzeppelin/contracts/access/Ownable.sol";
import {Pausable} from "@openzeppelin/contracts/utils/Pausable.sol";
import {ISignatureTransfer} from "permit2/src/interfaces/ISignatureTransfer.sol";

import {IntentEscrow} from "../../src/intents/IntentEscrow.sol";
import {IIntentEscrow} from "../../src/interfaces/IIntentEscrow.sol";
import {ISettlementVerifier} from "../../src/interfaces/ISettlementVerifier.sol";
import {ISolverRegistry} from "../../src/interfaces/ISolverRegistry.sol";
import {Fill, Order} from "../../src/libraries/IntentTypes.sol";
import {MockERC1271Wallet} from "../../src/mocks/MockERC1271Wallet.sol";
import {MockFeeOnTransferERC20} from "../../src/mocks/MockFeeOnTransferERC20.sol";
import {BaseTest} from "../utils/BaseTest.sol";

contract IntentEscrowTest is BaseTest {
    // ================================================================== constructor / admin

    function test_constructor_revertsOnZeroDependencies() public {
        vm.expectRevert(IIntentEscrow.ZeroAddress.selector);
        new IntentEscrow(owner, ISettlementVerifier(address(0)), registry, permit2, GRACE);
        vm.expectRevert(IIntentEscrow.ZeroAddress.selector);
        new IntentEscrow(owner, verifier, ISolverRegistry(address(0)), permit2, GRACE);
        vm.expectRevert(IIntentEscrow.ZeroAddress.selector);
        new IntentEscrow(owner, verifier, registry, ISignatureTransfer(address(0)), GRACE);
    }

    function test_constructor_revertsOnGraceOutOfBounds() public {
        vm.expectRevert(IIntentEscrow.InvalidConfig.selector);
        new IntentEscrow(owner, verifier, registry, permit2, 9 minutes);
        vm.expectRevert(IIntentEscrow.InvalidConfig.selector);
        new IntentEscrow(owner, verifier, registry, permit2, 7 days + 1);
    }

    function test_admin_onlyOwner() public {
        bytes memory err =
            abi.encodeWithSelector(Ownable.OwnableUnauthorizedAccount.selector, address(this));
        vm.expectRevert(err);
        escrow.setInputToken(address(usdc), false);
        vm.expectRevert(err);
        escrow.setDestinationDomain(1, true);
        vm.expectRevert(err);
        escrow.pause();
        vm.expectRevert(err);
        escrow.unpause();
    }

    function test_setInputToken_rejectsZero() public {
        vm.prank(owner);
        vm.expectRevert(IIntentEscrow.ZeroAddress.selector);
        escrow.setInputToken(address(0), true);
    }

    function test_admin_setters_emitAndApply() public {
        vm.startPrank(owner);
        vm.expectEmit(address(escrow));
        emit IIntentEscrow.InputTokenSet(address(usdc), false);
        escrow.setInputToken(address(usdc), false);
        vm.expectEmit(address(escrow));
        emit IIntentEscrow.DestinationDomainSet(77, true);
        escrow.setDestinationDomain(77, true);
        vm.stopPrank();
        assertFalse(escrow.allowedInputToken(address(usdc)));
        assertTrue(escrow.supportedDomain(77));
    }

    // ================================================================== open (allowance path)

    function test_open_happyPath() public {
        Order memory o = _defaultOrder();
        uint256 userBefore = usdc.balanceOf(user);
        bytes32 expectedId = escrow.getIntentId(o);

        vm.expectEmit(address(escrow));
        emit IIntentEscrow.IntentOpened(expectedId, user, o, false);
        bytes32 id = _open(o);

        assertEq(id, expectedId);
        assertEq(uint8(escrow.intentState(id).status), uint8(IIntentEscrow.Status.Open));
        assertEq(usdc.balanceOf(address(escrow)), o.inputAmount);
        assertEq(usdc.balanceOf(user), userBefore - o.inputAmount);
        assertEq(escrow.escrowedBalance(address(usdc)), o.inputAmount);
        assertTrue(escrow.isNonceUsed(user, o.nonce));
    }

    function test_open_intentIdIsEip712DigestBoundToChainAndEscrow() public view {
        Order memory o = _defaultOrder();
        assertEq(
            escrow.getIntentId(o), _toTypedDigest(escrow.domainSeparator(), _orderStructHash(o))
        );
        bytes32 expectedDomain = keccak256(
            abi.encode(
                keccak256(
                    "EIP712Domain(string name,string version,uint256 chainId,address verifyingContract)"
                ),
                keccak256("HyperMesh IntentEscrow"),
                keccak256("1"),
                block.chainid,
                address(escrow)
            )
        );
        assertEq(escrow.domainSeparator(), expectedDomain);
    }

    function test_open_byUserWithoutSignature() public {
        Order memory o = _defaultOrder();
        vm.prank(user);
        bytes32 id = escrow.open(o, "");
        assertEq(uint8(escrow.intentState(id).status), uint8(IIntentEscrow.Status.Open));
    }

    function test_open_erc1271Wallet() public {
        (address walletOwner, uint256 ownerPk) = makeAddrAndKey("walletOwner");
        MockERC1271Wallet wallet = new MockERC1271Wallet(walletOwner);
        usdc.mint(address(wallet), 10e6);
        vm.prank(walletOwner);
        wallet.approve(usdc, address(escrow), 10e6);

        Order memory o = _order(10e6, 7);
        o.user = address(wallet);
        bytes memory sig = _signOrder(ownerPk, o);
        vm.prank(relayer);
        escrow.open(o, sig);
        assertEq(usdc.balanceOf(address(escrow)), 10e6);

        // a signature from anyone else is rejected by the wallet
        Order memory o2 = _order(1e6, 8);
        o2.user = address(wallet);
        bytes memory bad = _signOrder(userPk, o2);
        vm.prank(relayer);
        vm.expectRevert(IIntentEscrow.InvalidSignature.selector);
        escrow.open(o2, bad);
    }

    function test_open_revertsOnBadSignature() public {
        Order memory o = _defaultOrder();
        (, uint256 otherPk) = makeAddrAndKey("mallory");
        bytes memory sig = _signOrder(otherPk, o);
        vm.prank(relayer);
        vm.expectRevert(IIntentEscrow.InvalidSignature.selector);
        escrow.open(o, sig);
    }

    function test_open_revertsWhenSignedOrderIsTampered() public {
        Order memory o = _defaultOrder();
        bytes memory sig = _signOrder(userPk, o);
        o.minOutputAmount -= 1; // relayer tries to lower the user's minimum
        vm.prank(relayer);
        vm.expectRevert(IIntentEscrow.InvalidSignature.selector);
        escrow.open(o, sig);
    }

    function test_open_revertsOnNonceReuse() public {
        Order memory o = _defaultOrder();
        _open(o);
        Order memory o2 = _order(5e6, o.nonce); // different order, same nonce
        bytes memory sig = _signOrder(userPk, o2);
        vm.prank(relayer);
        vm.expectRevert(
            abi.encodeWithSelector(IIntentEscrow.NonceAlreadyUsed.selector, user, o.nonce)
        );
        escrow.open(o2, sig);
    }

    function test_open_revertsOnReplayOfSameOrder() public {
        Order memory o = _defaultOrder();
        bytes memory sig = _signOrder(userPk, o);
        vm.prank(relayer);
        escrow.open(o, sig);
        vm.prank(relayer);
        vm.expectRevert(
            abi.encodeWithSelector(IIntentEscrow.NonceAlreadyUsed.selector, user, o.nonce)
        );
        escrow.open(o, sig);
    }

    function test_invalidateNonce_blocksSignedOrder() public {
        Order memory o = _defaultOrder();
        bytes memory sig = _signOrder(userPk, o);
        vm.expectEmit(address(escrow));
        emit IIntentEscrow.NonceInvalidated(user, o.nonce);
        vm.prank(user);
        escrow.invalidateNonce(o.nonce);
        vm.prank(relayer);
        vm.expectRevert(
            abi.encodeWithSelector(IIntentEscrow.NonceAlreadyUsed.selector, user, o.nonce)
        );
        escrow.open(o, sig);
    }

    function test_open_validation() public {
        Order memory o;

        o = _defaultOrder();
        o.inputAmount = 0;
        _expectOpenRevert(o, abi.encodeWithSelector(IIntentEscrow.ZeroAmount.selector));

        o = _defaultOrder();
        o.minOutputAmount = 0;
        _expectOpenRevert(o, abi.encodeWithSelector(IIntentEscrow.ZeroAmount.selector));

        o = _defaultOrder();
        o.recipient = bytes32(0);
        _expectOpenRevert(o, abi.encodeWithSelector(IIntentEscrow.ZeroAddress.selector));

        o = _defaultOrder();
        o.outputToken = bytes32(0);
        _expectOpenRevert(o, abi.encodeWithSelector(IIntentEscrow.ZeroAddress.selector));

        o = _defaultOrder();
        o.inputToken = address(0xdead);
        _expectOpenRevert(
            o, abi.encodeWithSelector(IIntentEscrow.TokenNotAllowed.selector, address(0xdead))
        );

        o = _defaultOrder();
        o.destinationDomain = 9999;
        _expectOpenRevert(
            o, abi.encodeWithSelector(IIntentEscrow.DomainNotSupported.selector, uint64(9999))
        );

        o = _defaultOrder();
        o.openDeadline = uint64(block.timestamp - 1);
        _expectOpenRevert(
            o, abi.encodeWithSelector(IIntentEscrow.OpenDeadlinePassed.selector, o.openDeadline)
        );

        o = _defaultOrder();
        o.fillDeadline = uint64(block.timestamp);
        _expectOpenRevert(
            o, abi.encodeWithSelector(IIntentEscrow.InvalidFillDeadline.selector, o.fillDeadline)
        );

        o = _defaultOrder();
        o.fillDeadline = uint64(block.timestamp + 7 days + 1);
        _expectOpenRevert(
            o, abi.encodeWithSelector(IIntentEscrow.InvalidFillDeadline.selector, o.fillDeadline)
        );

        o = _defaultOrder();
        o.openDeadline = o.fillDeadline + 1;
        _expectOpenRevert(
            o, abi.encodeWithSelector(IIntentEscrow.InvalidFillDeadline.selector, o.fillDeadline)
        );
    }

    function test_open_revertsOnZeroUser() public {
        Order memory o = _defaultOrder();
        o.user = address(0);
        vm.prank(relayer);
        vm.expectRevert(IIntentEscrow.ZeroAddress.selector);
        escrow.open(o, "");
    }

    function test_open_rejectsFeeOnTransferToken() public {
        MockFeeOnTransferERC20 fot = new MockFeeOnTransferERC20();
        vm.prank(owner);
        escrow.setInputToken(address(fot), true);
        fot.mint(user, 100e6);
        vm.prank(user);
        fot.approve(address(escrow), type(uint256).max);
        Order memory o = _order(100e6, 3);
        o.inputToken = address(fot);
        vm.prank(user);
        vm.expectRevert(
            abi.encodeWithSelector(IIntentEscrow.UnexpectedTransferAmount.selector, 100e6, 99e6)
        );
        escrow.open(o, "");
    }

    function test_open_revertsWhenPaused() public {
        vm.prank(owner);
        escrow.pause();
        Order memory o = _defaultOrder();
        bytes memory sig = _signOrder(userPk, o);
        vm.expectRevert(Pausable.EnforcedPause.selector);
        escrow.open(o, sig);
        vm.expectRevert(Pausable.EnforcedPause.selector);
        escrow.openWithPermit2(o, sig);
        vm.prank(owner);
        escrow.unpause();
        _open(o);
    }

    // ================================================================== open (Permit2 witness path)

    function test_openWithPermit2_happyPath() public {
        vm.prank(user);
        usdc.approve(address(escrow), 0); // prove no direct allowance is needed
        Order memory o = _defaultOrder();
        bytes memory sig = _signPermit2(userPk, o, address(escrow));
        vm.expectEmit(address(escrow));
        emit IIntentEscrow.IntentOpened(escrow.getIntentId(o), user, o, true);
        vm.prank(relayer);
        bytes32 id = escrow.openWithPermit2(o, sig);
        assertEq(uint8(escrow.intentState(id).status), uint8(IIntentEscrow.Status.Open));
        assertEq(usdc.balanceOf(address(escrow)), o.inputAmount);
    }

    function test_openWithPermit2_revertsWhenWitnessDiffers() public {
        Order memory o = _defaultOrder();
        bytes memory sig = _signPermit2(userPk, o, address(escrow));
        o.recipient = keccak256("attacker"); // tamper with order terms bound by the witness
        vm.prank(relayer);
        vm.expectRevert(); // Permit2 InvalidSigner()
        escrow.openWithPermit2(o, sig);
    }

    function test_openWithPermit2_revertsForOtherSpender() public {
        Order memory o = _defaultOrder();
        bytes memory sig = _signPermit2(userPk, o, address(0xbeef)); // signed for another spender
        vm.prank(relayer);
        vm.expectRevert();
        escrow.openWithPermit2(o, sig);
    }

    // ================================================================== claim

    function test_claim_happyPath() public {
        Order memory o = _defaultOrder();
        bytes32 id = _open(o);
        vm.expectEmit(address(escrow));
        emit IIntentEscrow.IntentClaimed(id, solver);
        vm.prank(solver);
        escrow.claim(o);
        IntentEscrow.IntentState memory st = escrow.intentState(id);
        assertEq(uint8(st.status), uint8(IIntentEscrow.Status.Claimed));
        assertEq(st.solver, solver);
        assertEq(registry.solverInfo(solver).locked, BOND);
    }

    function test_claim_revertsWhenNotOpen() public {
        Order memory o = _defaultOrder();
        bytes32 id = escrow.getIntentId(o);
        vm.prank(solver);
        vm.expectRevert(
            abi.encodeWithSelector(
                IIntentEscrow.InvalidStatus.selector, id, IIntentEscrow.Status.None
            )
        );
        escrow.claim(o);

        _openAndClaim(o);
        _registerSolver(solver2, MIN_STAKE);
        vm.prank(solver2);
        vm.expectRevert(
            abi.encodeWithSelector(
                IIntentEscrow.InvalidStatus.selector, id, IIntentEscrow.Status.Claimed
            )
        );
        escrow.claim(o);
    }

    function test_claim_revertsAfterFillDeadline() public {
        Order memory o = _defaultOrder();
        _open(o);
        vm.warp(o.fillDeadline + 1);
        vm.prank(solver);
        vm.expectRevert(
            abi.encodeWithSelector(IIntentEscrow.FillDeadlinePassed.selector, o.fillDeadline)
        );
        escrow.claim(o);
    }

    function test_claim_exclusiveSolver() public {
        _registerSolver(solver2, MIN_STAKE);
        Order memory o = _defaultOrder();
        o.exclusiveSolver = solver2;
        _open(o);
        vm.prank(solver);
        vm.expectRevert(abi.encodeWithSelector(IIntentEscrow.NotExclusiveSolver.selector, solver2));
        escrow.claim(o);
        vm.prank(solver2);
        escrow.claim(o);
    }

    function test_claim_rejectsUnbondedSolver() public {
        Order memory o = _defaultOrder();
        _open(o);
        address stranger = makeAddr("unregistered");
        vm.prank(stranger);
        vm.expectRevert(ISolverRegistry.NotRegistered.selector);
        escrow.claim(o);
    }

    function test_claim_rejectsSolverWithoutFreeStake() public {
        // MIN_STAKE*2 stake and BOND=100: 20 bonds max. Withdraw down to exactly one bond free.
        vm.prank(solver);
        registry.requestWithdrawal(MIN_STAKE * 2 - MIN_STAKE); // stake = MIN_STAKE (10 bonds)
        for (uint256 i = 0; i < 10; ++i) {
            Order memory oi = _order(1e6, 100 + i);
            _openAndClaim(oi);
        }
        Order memory o = _order(1e6, 999);
        _open(o);
        vm.prank(solver);
        vm.expectRevert(
            abi.encodeWithSelector(ISolverRegistry.InsufficientFreeStake.selector, 0, BOND)
        );
        escrow.claim(o);
    }

    function test_claim_revertsWhenPaused() public {
        Order memory o = _defaultOrder();
        _open(o);
        vm.prank(owner);
        escrow.pause();
        vm.prank(solver);
        vm.expectRevert(Pausable.EnforcedPause.selector);
        escrow.claim(o);
    }

    // ================================================================== settle

    function test_settle_happyPath() public {
        Order memory o = _defaultOrder();
        bytes32 id = _openAndClaim(o);
        Fill memory f = _fill(id, o, solver);
        bytes[] memory sigs = _attest(f, THRESHOLD);
        uint256 solverBefore = usdc.balanceOf(solver);

        vm.expectEmit(address(escrow));
        emit IIntentEscrow.IntentSettled(
            id, solver, f.destinationTxRef, f.outputAmount, verifier.fillDigest(f)
        );
        vm.prank(relayer);
        escrow.settle(o, f, sigs);

        assertEq(uint8(escrow.intentState(id).status), uint8(IIntentEscrow.Status.Settled));
        assertEq(usdc.balanceOf(solver), solverBefore + o.inputAmount);
        assertEq(usdc.balanceOf(address(escrow)), 0);
        assertEq(escrow.escrowedBalance(address(usdc)), 0);
        assertEq(registry.solverInfo(solver).locked, 0);
        assertEq(registry.solverInfo(solver).successfulFills, 1);
    }

    function test_settle_withMoreThanThresholdSignatures() public {
        Order memory o = _defaultOrder();
        bytes32 id = _openAndClaim(o);
        Fill memory f = _fill(id, o, solver);
        escrow.settle(o, f, _attest(f, N_ATTESTERS));
        assertEq(uint8(escrow.intentState(id).status), uint8(IIntentEscrow.Status.Settled));
    }

    function test_settle_acceptsOverfillAndExactDeadline() public {
        Order memory o = _defaultOrder();
        bytes32 id = _openAndClaim(o);
        Fill memory f = _fill(id, o, solver);
        f.outputAmount = o.minOutputAmount + 1;
        f.fillTimestamp = o.fillDeadline;
        escrow.settle(o, f, _attest(f, THRESHOLD));
        assertEq(uint8(escrow.intentState(id).status), uint8(IIntentEscrow.Status.Settled));
    }

    function test_settle_rejectsDuplicateSettlement() public {
        Order memory o = _defaultOrder();
        bytes32 id = _openAndClaim(o);
        Fill memory f = _fill(id, o, solver);
        bytes[] memory sigs = _attest(f, THRESHOLD);
        escrow.settle(o, f, sigs);
        vm.expectRevert(
            abi.encodeWithSelector(
                IIntentEscrow.InvalidStatus.selector, id, IIntentEscrow.Status.Settled
            )
        );
        escrow.settle(o, f, sigs);
    }

    function test_settle_rejectsUnclaimedIntent() public {
        Order memory o = _defaultOrder();
        bytes32 id = _open(o);
        Fill memory f = _fill(id, o, solver);
        bytes[] memory sigs = _attest(f, THRESHOLD);
        vm.expectRevert(
            abi.encodeWithSelector(
                IIntentEscrow.InvalidStatus.selector, id, IIntentEscrow.Status.Open
            )
        );
        escrow.settle(o, f, sigs);
    }

    function test_settle_rejectsAttestationForAnotherIntent() public {
        Order memory a = _order(10e6, 1);
        Order memory b = _order(10e6, 2);
        bytes32 idA = _openAndClaim(a);
        _openAndClaim(b);
        Fill memory fA = _fill(idA, a, solver);
        bytes[] memory sigsA = _attest(fA, THRESHOLD);
        escrow.settle(a, fA, sigsA);
        // replay A's attestation against B
        bytes32 idB = escrow.getIntentId(b);
        vm.expectRevert(abi.encodeWithSelector(IIntentEscrow.FillMismatch.selector, idB));
        escrow.settle(b, fA, sigsA);
    }

    function test_settle_rejectsAttestationForAnotherEscrow() public {
        Order memory o = _defaultOrder();
        bytes32 id = _openAndClaim(o);
        Fill memory f = _fill(id, o, solver);
        f.escrow = address(0xE5C);
        bytes[] memory sigs = _attest(f, THRESHOLD);
        vm.expectRevert(abi.encodeWithSelector(IIntentEscrow.FillMismatch.selector, id));
        escrow.settle(o, f, sigs);
    }

    function test_settle_rejectsAttestationSignedForAnotherChain() public {
        Order memory o = _defaultOrder();
        bytes32 id = _openAndClaim(o);
        Fill memory f = _fill(id, o, solver);
        // Same committee, same message, but signed under a domain with a different chainId.
        bytes32 otherChainDomain = keccak256(
            abi.encode(
                keccak256(
                    "EIP712Domain(string name,string version,uint256 chainId,address verifyingContract)"
                ),
                keccak256("HyperMesh SettlementVerifier"),
                keccak256("1"),
                block.chainid + 1,
                address(verifier)
            )
        );
        bytes[] memory sigs = _attestWith(f, attesterPks, THRESHOLD, otherChainDomain);
        vm.expectRevert(); // recovered signers are not committee members
        escrow.settle(o, f, sigs);
    }

    function test_settle_rejectsFillByAnotherSolver() public {
        Order memory o = _defaultOrder();
        bytes32 id = _openAndClaim(o);
        Fill memory f = _fill(id, o, solver2);
        bytes[] memory sigs = _attest(f, THRESHOLD);
        vm.expectRevert(abi.encodeWithSelector(IIntentEscrow.WrongSolver.selector, solver, solver2));
        escrow.settle(o, f, sigs);
    }

    function test_settle_rejectsInsufficientAttestations() public {
        Order memory o = _defaultOrder();
        bytes32 id = _openAndClaim(o);
        Fill memory f = _fill(id, o, solver);
        bytes[] memory sigs = _attest(f, THRESHOLD - 1);
        vm.expectRevert(
            abi.encodeWithSelector(
                ISettlementVerifier.InsufficientSignatures.selector, 2, THRESHOLD
            )
        );
        escrow.settle(o, f, sigs);
    }

    function test_settle_minorityCompromiseCannotSettle() public {
        // 2 real attesters + 1 attacker key: the attacker isn't a member, so settlement fails.
        Order memory o = _defaultOrder();
        bytes32 id = _openAndClaim(o);
        Fill memory f = _fill(id, o, solver); // a forged "valid-looking" fill that never happened
        (, uint256 attackerPk) = makeAddrAndKey("attacker");
        uint256[] memory pks = new uint256[](3);
        pks[0] = attesterPks[0];
        pks[1] = attesterPks[1];
        pks[2] = attackerPk;
        bytes[] memory sigs = _attestWith(f, pks, 3, verifier.domainSeparator());
        vm.expectRevert(); // SignersNotSorted or UnknownSigner, depending on attacker address order
        escrow.settle(o, f, sigs);
    }

    function test_settle_rejectsDuplicateSignerSignatures() public {
        Order memory o = _defaultOrder();
        bytes32 id = _openAndClaim(o);
        Fill memory f = _fill(id, o, solver);
        uint256[] memory pks = new uint256[](3);
        pks[0] = attesterPks[0];
        pks[1] = attesterPks[0];
        pks[2] = attesterPks[0];
        bytes[] memory sigs = _attestWith(f, pks, 3, verifier.domainSeparator());
        vm.expectRevert(ISettlementVerifier.SignersNotSorted.selector);
        escrow.settle(o, f, sigs);
    }

    function test_settle_rejectsEachTermViolation() public {
        Order memory o = _defaultOrder();
        bytes32 id = _openAndClaim(o);
        Fill memory f;

        f = _fill(id, o, solver);
        f.outputAmount = o.minOutputAmount - 1;
        _expectSettleMismatch(o, f, id);

        f = _fill(id, o, solver);
        f.recipient = keccak256("someone else");
        _expectSettleMismatch(o, f, id);

        f = _fill(id, o, solver);
        f.outputToken = keccak256("other token");
        _expectSettleMismatch(o, f, id);

        f = _fill(id, o, solver);
        f.destinationDomain = SUI_TESTNET;
        _expectSettleMismatch(o, f, id);

        f = _fill(id, o, solver);
        f.fillTimestamp = o.fillDeadline + 1;
        _expectSettleMismatch(o, f, id);
    }

    function test_settle_withinGraceAfterDeadline() public {
        Order memory o = _defaultOrder();
        bytes32 id = _openAndClaim(o);
        Fill memory f = _fill(id, o, solver); // filled in time
        vm.warp(o.fillDeadline + GRACE); // attestation arrives late but within grace
        escrow.settle(o, f, _attest(f, THRESHOLD));
        assertEq(uint8(escrow.intentState(id).status), uint8(IIntentEscrow.Status.Settled));
    }

    function test_settle_worksWhilePaused() public {
        Order memory o = _defaultOrder();
        bytes32 id = _openAndClaim(o);
        vm.prank(owner);
        escrow.pause();
        Fill memory f = _fill(id, o, solver);
        escrow.settle(o, f, _attest(f, THRESHOLD));
        assertEq(uint8(escrow.intentState(id).status), uint8(IIntentEscrow.Status.Settled));
    }

    // ================================================================== reportInvalidFill

    function test_reportInvalidFill_slashesAndRefunds() public {
        Order memory o = _defaultOrder();
        bytes32 id = _openAndClaim(o);
        Fill memory f = _fill(id, o, solver);
        f.outputAmount = o.minOutputAmount - 1; // underfilled
        bytes[] memory sigs = _attest(f, THRESHOLD);
        uint256 userBefore = usdc.balanceOf(user);

        vm.expectEmit(address(escrow));
        emit IIntentEscrow.InvalidFillReported(
            id, solver, f.destinationTxRef, verifier.fillDigest(f)
        );
        escrow.reportInvalidFill(o, f, sigs);

        assertEq(uint8(escrow.intentState(id).status), uint8(IIntentEscrow.Status.Refunded));
        assertEq(usdc.balanceOf(user), userBefore + o.inputAmount + BOND); // refund + slashed bond
        SolverRegistryView memory v = _solverView(solver);
        assertEq(v.locked, 0);
        assertEq(v.stake, MIN_STAKE * 2 - BOND);
        assertEq(v.slashes, 1);
    }

    function test_reportInvalidFill_rejectsValidFill() public {
        Order memory o = _defaultOrder();
        bytes32 id = _openAndClaim(o);
        Fill memory f = _fill(id, o, solver);
        bytes[] memory sigs = _attest(f, THRESHOLD);
        vm.expectRevert(abi.encodeWithSelector(IIntentEscrow.FillMatchesOrder.selector, id));
        escrow.reportInvalidFill(o, f, sigs);
    }

    function test_reportInvalidFill_requiresAttestation() public {
        Order memory o = _defaultOrder();
        bytes32 id = _openAndClaim(o);
        Fill memory f = _fill(id, o, solver);
        f.recipient = keccak256("x");
        vm.expectRevert(
            abi.encodeWithSelector(
                ISettlementVerifier.InsufficientSignatures.selector, 0, THRESHOLD
            )
        );
        escrow.reportInvalidFill(o, f, new bytes[](0));
    }

    function test_reportInvalidFill_rejectsOtherSolversFill() public {
        Order memory o = _defaultOrder();
        bytes32 id = _openAndClaim(o);
        Fill memory f = _fill(id, o, solver2);
        f.outputAmount = 1;
        bytes[] memory sigs = _attest(f, THRESHOLD);
        vm.expectRevert(abi.encodeWithSelector(IIntentEscrow.WrongSolver.selector, solver, solver2));
        escrow.reportInvalidFill(o, f, sigs);
    }

    function test_reportInvalidFill_rejectsWhenNotClaimed() public {
        Order memory o = _defaultOrder();
        bytes32 id = _open(o);
        Fill memory f = _fill(id, o, solver);
        vm.expectRevert(
            abi.encodeWithSelector(
                IIntentEscrow.InvalidStatus.selector, id, IIntentEscrow.Status.Open
            )
        );
        escrow.reportInvalidFill(o, f, new bytes[](0));
    }

    // ================================================================== refund

    function test_refund_unclaimedAfterDeadline() public {
        Order memory o = _defaultOrder();
        bytes32 id = _open(o);
        uint256 userBefore = usdc.balanceOf(user);

        vm.warp(o.fillDeadline);
        vm.expectRevert(
            abi.encodeWithSelector(IIntentEscrow.RefundNotYetAvailable.selector, o.fillDeadline + 1)
        );
        escrow.refund(o);

        vm.warp(o.fillDeadline + 1);
        vm.expectEmit(address(escrow));
        emit IIntentEscrow.IntentRefunded(id, user, false);
        vm.prank(relayer); // anyone can trigger; funds go to the user
        escrow.refund(o);
        assertEq(usdc.balanceOf(user), userBefore + o.inputAmount);
        assertEq(uint8(escrow.intentState(id).status), uint8(IIntentEscrow.Status.Refunded));
    }

    function test_refund_claimedSlashesAfterGrace() public {
        Order memory o = _defaultOrder();
        bytes32 id = _openAndClaim(o);
        uint256 userBefore = usdc.balanceOf(user);
        uint64 availableAt = o.fillDeadline + GRACE + 1;

        vm.warp(availableAt - 1);
        vm.expectRevert(
            abi.encodeWithSelector(IIntentEscrow.RefundNotYetAvailable.selector, availableAt)
        );
        escrow.refund(o);

        vm.warp(availableAt);
        vm.expectEmit(address(registry));
        emit ISolverRegistry.Slashed(
            solver, id, BOND, user, ISolverRegistry.SlashReason.FailedToFill
        );
        escrow.refund(o);
        assertEq(usdc.balanceOf(user), userBefore + o.inputAmount + BOND);
        assertEq(_solverView(solver).slashes, 1);

        // a late attestation can no longer settle
        Fill memory f = _fill(id, o, solver);
        bytes[] memory sigs = _attest(f, THRESHOLD);
        vm.expectRevert(
            abi.encodeWithSelector(
                IIntentEscrow.InvalidStatus.selector, id, IIntentEscrow.Status.Refunded
            )
        );
        escrow.settle(o, f, sigs);
    }

    function test_refund_rejectsTerminalOrUnknown() public {
        Order memory o = _defaultOrder();
        bytes32 id = escrow.getIntentId(o);
        vm.expectRevert(
            abi.encodeWithSelector(
                IIntentEscrow.InvalidStatus.selector, id, IIntentEscrow.Status.None
            )
        );
        escrow.refund(o);

        _openAndClaim(o);
        Fill memory f = _fill(id, o, solver);
        escrow.settle(o, f, _attest(f, THRESHOLD));
        vm.warp(o.fillDeadline + GRACE + 1);
        vm.expectRevert(
            abi.encodeWithSelector(
                IIntentEscrow.InvalidStatus.selector, id, IIntentEscrow.Status.Settled
            )
        );
        escrow.refund(o);
    }

    // ================================================================== cancel

    function test_cancel_openIntent() public {
        Order memory o = _defaultOrder();
        bytes32 id = _open(o);
        uint256 before = usdc.balanceOf(user);
        vm.expectEmit(address(escrow));
        emit IIntentEscrow.IntentCancelled(id, user);
        vm.prank(user);
        escrow.cancel(o);
        assertEq(usdc.balanceOf(user), before + o.inputAmount);
        assertEq(uint8(escrow.intentState(id).status), uint8(IIntentEscrow.Status.Cancelled));
    }

    function test_cancel_onlyUser() public {
        Order memory o = _defaultOrder();
        _open(o);
        vm.prank(relayer);
        vm.expectRevert(IIntentEscrow.NotUser.selector);
        escrow.cancel(o);
    }

    function test_cancel_rejectedOnceClaimed() public {
        Order memory o = _defaultOrder();
        bytes32 id = _openAndClaim(o);
        vm.prank(user);
        vm.expectRevert(
            abi.encodeWithSelector(
                IIntentEscrow.InvalidStatus.selector, id, IIntentEscrow.Status.Claimed
            )
        );
        escrow.cancel(o);
    }

    // ================================================================== helpers

    struct SolverRegistryView {
        uint128 stake;
        uint128 locked;
        uint32 slashes;
    }

    function _solverView(address who) internal view returns (SolverRegistryView memory v) {
        v.stake = registry.solverInfo(who).stake;
        v.locked = registry.solverInfo(who).locked;
        v.slashes = registry.solverInfo(who).slashes;
    }

    function _expectOpenRevert(Order memory o, bytes memory err) internal {
        bytes memory sig = _signOrder(userPk, o);
        vm.prank(relayer);
        vm.expectRevert(err);
        escrow.open(o, sig);
    }

    function _expectSettleMismatch(Order memory o, Fill memory f, bytes32 id) internal {
        bytes[] memory sigs = _attest(f, THRESHOLD);
        vm.expectRevert(abi.encodeWithSelector(IIntentEscrow.FillMismatch.selector, id));
        escrow.settle(o, f, sigs);
    }
}
