// SPDX-License-Identifier: MIT
pragma solidity 0.8.39;

import {Test} from "forge-std/Test.sol";
import {ISignatureTransfer} from "permit2/src/interfaces/ISignatureTransfer.sol";

import {IntentEscrow} from "../../src/intents/IntentEscrow.sol";
import {Fill, IntentTypes, Order} from "../../src/libraries/IntentTypes.sol";
import {MockERC20} from "../../src/mocks/MockERC20.sol";
import {SettlementVerifier} from "../../src/settlement/SettlementVerifier.sol";
import {SolverRegistry} from "../../src/solvers/SolverRegistry.sol";
import {Permit2Etch} from "./Permit2Etch.sol";

/// @notice Shared fixture: a 3-of-5 committee, registry, escrow, Permit2, tokens, user and solvers.
abstract contract BaseTest is Test {
    // Destination domain ids (docs/specs/domains.md).
    uint64 internal constant SOLANA_DEVNET = 1002;
    uint64 internal constant SUI_TESTNET = 2002;

    uint128 internal constant MIN_STAKE = 1000e6;
    uint128 internal constant BOND = 100e6;
    uint64 internal constant COOLDOWN = 3 days;
    uint64 internal constant ROTATION_DELAY = 2 days;
    uint64 internal constant GRACE = 1 hours;
    uint8 internal constant THRESHOLD = 3;
    uint256 internal constant N_ATTESTERS = 5;

    address internal owner = makeAddr("owner");
    uint256 internal userPk;
    address internal user;
    address internal solver = makeAddr("solver");
    address internal solver2 = makeAddr("solver2");
    address internal relayer = makeAddr("relayer");

    // Attester keys sorted by address (the verifier requires ascending signer order).
    uint256[] internal attesterPks;
    address[] internal attesters;

    MockERC20 internal usdc; // input + stake asset (6 decimals)
    SettlementVerifier internal verifier;
    SolverRegistry internal registry;
    IntentEscrow internal escrow;
    ISignatureTransfer internal permit2;

    bytes32 internal constant OUTPUT_TOKEN = keccak256("solana:usdc-mint");
    bytes32 internal constant RECIPIENT = keccak256("solana:recipient");

    function setUp() public virtual {
        vm.warp(1_750_000_000);
        (user, userPk) = makeAddrAndKey("user");
        _makeAttesters(N_ATTESTERS, "attester");

        usdc = new MockERC20("USD Coin (test)", "USDC", 6);
        permit2 = ISignatureTransfer(Permit2Etch.install(vm));
        verifier = new SettlementVerifier(owner, attesters, THRESHOLD, ROTATION_DELAY);
        registry = new SolverRegistry(owner, usdc, MIN_STAKE, BOND, COOLDOWN);
        escrow = new IntentEscrow(owner, verifier, registry, permit2, GRACE);

        vm.startPrank(owner);
        registry.bindEscrow(address(escrow));
        escrow.setInputToken(address(usdc), true);
        escrow.setDestinationDomain(SOLANA_DEVNET, true);
        escrow.setDestinationDomain(SUI_TESTNET, true);
        vm.stopPrank();

        usdc.mint(user, 1_000_000e6);
        vm.prank(user);
        usdc.approve(address(escrow), type(uint256).max);
        vm.prank(user);
        usdc.approve(address(permit2), type(uint256).max);

        _registerSolver(solver, MIN_STAKE * 2);
    }

    // ------------------------------------------------------------------ actors

    function _makeAttesters(uint256 n, string memory label) internal {
        delete attesters;
        delete attesterPks;
        for (uint256 i = 0; i < n; ++i) {
            (address a, uint256 pk) = makeAddrAndKey(string.concat(label, vm.toString(i)));
            attesters.push(a);
            attesterPks.push(pk);
        }
        // insertion sort by address
        for (uint256 i = 1; i < n; ++i) {
            for (uint256 j = i; j > 0 && attesters[j - 1] > attesters[j]; --j) {
                (attesters[j - 1], attesters[j]) = (attesters[j], attesters[j - 1]);
                (attesterPks[j - 1], attesterPks[j]) = (attesterPks[j], attesterPks[j - 1]);
            }
        }
    }

    function _registerSolver(address who, uint128 stake) internal {
        usdc.mint(who, stake);
        vm.startPrank(who);
        usdc.approve(address(registry), type(uint256).max);
        registry.register(stake);
        vm.stopPrank();
    }

    // ------------------------------------------------------------------ orders

    function _order(uint256 amount, uint256 nonce) internal view returns (Order memory o) {
        o = Order({
            user: user,
            inputToken: address(usdc),
            inputAmount: amount,
            destinationDomain: SOLANA_DEVNET,
            outputToken: OUTPUT_TOKEN,
            minOutputAmount: uint64(amount * 99 / 100),
            recipient: RECIPIENT,
            exclusiveSolver: address(0),
            nonce: nonce,
            openDeadline: uint64(block.timestamp + 10 minutes),
            fillDeadline: uint64(block.timestamp + 1 hours)
        });
    }

    function _defaultOrder() internal view returns (Order memory) {
        return _order(1000e6, 1);
    }

    function _orderStructHash(Order memory o) internal pure returns (bytes32) {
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

    function _toTypedDigest(bytes32 domainSeparator, bytes32 structHash)
        internal
        pure
        returns (bytes32)
    {
        return keccak256(abi.encodePacked("\x19\x01", domainSeparator, structHash));
    }

    function _signOrder(uint256 pk, Order memory o) internal view returns (bytes memory) {
        bytes32 digest = _toTypedDigest(escrow.domainSeparator(), _orderStructHash(o));
        (uint8 v, bytes32 r, bytes32 s) = vm.sign(pk, digest);
        return abi.encodePacked(r, s, v);
    }

    /// Permit2 PermitWitnessTransferFrom signature, built independently from the Permit2 spec.
    function _signPermit2(uint256 pk, Order memory o, address spender)
        internal
        view
        returns (bytes memory)
    {
        bytes32 tokenPermissionsTypehash =
            keccak256("TokenPermissions(address token,uint256 amount)");
        bytes32 typehash = keccak256(
            abi.encodePacked(
                "PermitWitnessTransferFrom(TokenPermissions permitted,address spender,uint256 nonce,uint256 deadline,",
                IntentTypes.PERMIT2_WITNESS_TYPE_STRING
            )
        );
        bytes32 structHash = keccak256(
            abi.encode(
                typehash,
                keccak256(abi.encode(tokenPermissionsTypehash, o.inputToken, o.inputAmount)),
                spender,
                o.nonce,
                uint256(o.openDeadline),
                _orderStructHash(o)
            )
        );
        bytes32 digest = _toTypedDigest(permit2.DOMAIN_SEPARATOR(), structHash);
        (uint8 v, bytes32 r, bytes32 s) = vm.sign(pk, digest);
        return abi.encodePacked(r, s, v);
    }

    function _open(Order memory o) internal returns (bytes32 id) {
        bytes memory sig = _signOrder(userPk, o);
        vm.prank(relayer);
        id = escrow.open(o, sig);
    }

    function _openAndClaim(Order memory o) internal returns (bytes32 id) {
        id = _open(o);
        vm.prank(solver);
        escrow.claim(o);
    }

    // ------------------------------------------------------------------ fills / attestations

    function _fill(bytes32 id, Order memory o, address by) internal view returns (Fill memory) {
        return Fill({
            intentId: id,
            escrow: address(escrow),
            destinationDomain: o.destinationDomain,
            destinationTxRef: keccak256(abi.encode("dest-tx", id)),
            outputToken: o.outputToken,
            outputAmount: o.minOutputAmount,
            recipient: o.recipient,
            solver: by,
            fillTimestamp: uint64(block.timestamp)
        });
    }

    function _fillStructHash(Fill memory f) internal pure returns (bytes32) {
        return keccak256(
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
    }

    /// Signs with the first `k` attesters (ascending address order).
    function _attest(Fill memory f, uint256 k) internal view returns (bytes[] memory sigs) {
        return _attestWith(f, attesterPks, k, verifier.domainSeparator());
    }

    function _attestWith(Fill memory f, uint256[] memory pks, uint256 k, bytes32 domain)
        internal
        pure
        returns (bytes[] memory sigs)
    {
        bytes32 digest = _toTypedDigest(domain, _fillStructHash(f));
        sigs = new bytes[](k);
        for (uint256 i = 0; i < k; ++i) {
            (uint8 v, bytes32 r, bytes32 s) = vm.sign(pks[i], digest);
            sigs[i] = abi.encodePacked(r, s, v);
        }
    }
}
