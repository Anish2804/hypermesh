// SPDX-License-Identifier: MIT
pragma solidity 0.8.39;

import {Ownable} from "@openzeppelin/contracts/access/Ownable.sol";
import {IERC20} from "@openzeppelin/contracts/token/ERC20/IERC20.sol";

import {ISolverRegistry} from "../../src/interfaces/ISolverRegistry.sol";
import {SolverRegistry} from "../../src/solvers/SolverRegistry.sol";
import {BaseTest} from "../utils/BaseTest.sol";

contract SolverRegistryTest is BaseTest {
    bytes32 internal constant ID = keccak256("intent-1");
    bytes32 internal constant ID2 = keccak256("intent-2");

    function test_constructor_validation() public {
        vm.expectRevert(ISolverRegistry.ZeroAddress.selector);
        new SolverRegistry(owner, IERC20(address(0)), MIN_STAKE, BOND, COOLDOWN);
        vm.expectRevert(ISolverRegistry.InvalidConfig.selector);
        new SolverRegistry(owner, usdc, MIN_STAKE, 0, COOLDOWN);
        vm.expectRevert(ISolverRegistry.InvalidConfig.selector);
        new SolverRegistry(owner, usdc, BOND - 1, BOND, COOLDOWN);
        vm.expectRevert(ISolverRegistry.InvalidConfig.selector);
        new SolverRegistry(owner, usdc, MIN_STAKE, BOND, 0);
        vm.expectRevert(ISolverRegistry.InvalidConfig.selector);
        new SolverRegistry(owner, usdc, MIN_STAKE, BOND, 30 days + 1);
    }

    function test_bindEscrow_onceOnlyByOwner() public {
        SolverRegistry r = new SolverRegistry(owner, usdc, MIN_STAKE, BOND, COOLDOWN);
        vm.expectRevert(
            abi.encodeWithSelector(Ownable.OwnableUnauthorizedAccount.selector, address(this))
        );
        r.bindEscrow(address(1));
        vm.startPrank(owner);
        vm.expectRevert(ISolverRegistry.ZeroAddress.selector);
        r.bindEscrow(address(0));
        vm.expectEmit(address(r));
        emit ISolverRegistry.EscrowBound(address(1));
        r.bindEscrow(address(1));
        vm.expectRevert(ISolverRegistry.EscrowAlreadyBound.selector);
        r.bindEscrow(address(2));
        vm.stopPrank();
    }

    function test_register() public {
        SolverRegistry.SolverInfo memory info = registry.solverInfo(solver);
        assertTrue(info.registered);
        assertEq(info.stake, MIN_STAKE * 2);
        assertEq(usdc.balanceOf(address(registry)), MIN_STAKE * 2);
        assertTrue(registry.canClaim(solver));
        assertEq(registry.freeStake(solver), MIN_STAKE * 2);
    }

    function test_register_revertsBelowMinimumOrTwice() public {
        address s = makeAddr("s");
        usdc.mint(s, MIN_STAKE);
        vm.startPrank(s);
        usdc.approve(address(registry), type(uint256).max);
        vm.expectRevert(
            abi.encodeWithSelector(
                ISolverRegistry.StakeBelowMinimum.selector, MIN_STAKE - 1, MIN_STAKE
            )
        );
        registry.register(MIN_STAKE - 1);
        registry.register(MIN_STAKE);
        vm.expectRevert(ISolverRegistry.AlreadyRegistered.selector);
        registry.register(MIN_STAKE);
        vm.stopPrank();
    }

    function test_addStake() public {
        usdc.mint(solver, 5e6);
        vm.prank(solver);
        registry.addStake(5e6);
        assertEq(registry.solverInfo(solver).stake, MIN_STAKE * 2 + 5e6);
        vm.prank(solver);
        vm.expectRevert(ISolverRegistry.ZeroAmount.selector);
        registry.addStake(0);
        vm.prank(makeAddr("nobody"));
        vm.expectRevert(ISolverRegistry.NotRegistered.selector);
        registry.addStake(1);
    }

    function test_withdrawal_cooldownFlow() public {
        vm.startPrank(solver);
        vm.expectRevert(ISolverRegistry.ZeroAmount.selector);
        registry.requestWithdrawal(0);
        registry.requestWithdrawal(MIN_STAKE);
        uint64 readyAt = uint64(block.timestamp) + COOLDOWN;
        assertEq(registry.solverInfo(solver).pendingWithdrawal, MIN_STAKE);
        assertEq(registry.solverInfo(solver).withdrawableAt, readyAt);

        vm.expectRevert(
            abi.encodeWithSelector(ISolverRegistry.WithdrawalNotReady.selector, readyAt)
        );
        registry.withdraw();
        vm.warp(readyAt);
        uint256 before = usdc.balanceOf(solver);
        registry.withdraw();
        assertEq(usdc.balanceOf(solver), before + MIN_STAKE);
        vm.expectRevert(ISolverRegistry.NothingToWithdraw.selector);
        registry.withdraw();
        vm.stopPrank();
    }

    function test_requestWithdrawal_cannotTouchLockedBond() public {
        vm.prank(address(escrow));
        registry.lockBond(solver, ID);
        uint128 free = MIN_STAKE * 2 - BOND;
        vm.prank(solver);
        vm.expectRevert(
            abi.encodeWithSelector(ISolverRegistry.InsufficientFreeStake.selector, free, free + 1)
        );
        registry.requestWithdrawal(free + 1);
        vm.prank(makeAddr("nobody"));
        vm.expectRevert(ISolverRegistry.NotRegistered.selector);
        registry.requestWithdrawal(1);
    }

    function test_escrowHooks_onlyEscrow() public {
        vm.expectRevert(ISolverRegistry.OnlyEscrow.selector);
        registry.lockBond(solver, ID);
        vm.expectRevert(ISolverRegistry.OnlyEscrow.selector);
        registry.releaseBond(ID);
        vm.expectRevert(ISolverRegistry.OnlyEscrow.selector);
        registry.slash(ID, user, ISolverRegistry.SlashReason.FailedToFill);
    }

    function test_lockReleaseSlash() public {
        vm.startPrank(address(escrow));
        vm.expectEmit(address(registry));
        emit ISolverRegistry.BondLocked(solver, ID, BOND);
        registry.lockBond(solver, ID);
        vm.expectRevert(abi.encodeWithSelector(ISolverRegistry.BondExists.selector, ID));
        registry.lockBond(solver, ID);
        registry.lockBond(solver, ID2);
        assertEq(registry.solverInfo(solver).locked, 2 * BOND);

        (address s1, uint256 a1) = registry.releaseBond(ID);
        assertEq(s1, solver);
        assertEq(a1, BOND);
        vm.expectRevert(abi.encodeWithSelector(ISolverRegistry.NoBond.selector, ID));
        registry.releaseBond(ID);

        vm.expectRevert(ISolverRegistry.ZeroAddress.selector);
        registry.slash(ID2, address(0), ISolverRegistry.SlashReason.InvalidFill);
        (address s2, uint256 a2) =
            registry.slash(ID2, user, ISolverRegistry.SlashReason.InvalidFill);
        assertEq(s2, solver);
        assertEq(a2, BOND);
        vm.expectRevert(abi.encodeWithSelector(ISolverRegistry.NoBond.selector, ID2));
        registry.slash(ID2, user, ISolverRegistry.SlashReason.InvalidFill);
        vm.stopPrank();

        SolverRegistry.SolverInfo memory info = registry.solverInfo(solver);
        assertEq(info.locked, 0);
        assertEq(info.stake, MIN_STAKE * 2 - BOND);
        assertEq(info.successfulFills, 1);
        assertEq(info.slashes, 1);
    }

    function test_lockBond_requiresRegistrationAndMinimumStake() public {
        vm.prank(address(escrow));
        vm.expectRevert(ISolverRegistry.NotRegistered.selector);
        registry.lockBond(makeAddr("nobody"), ID);

        // drop the solver below minStake (all free stake withdrawn)
        vm.prank(solver);
        registry.requestWithdrawal(MIN_STAKE + 1);
        assertFalse(registry.canClaim(solver));
        vm.prank(address(escrow));
        vm.expectRevert(
            abi.encodeWithSelector(
                ISolverRegistry.StakeBelowMinimum.selector, MIN_STAKE - 1, MIN_STAKE
            )
        );
        registry.lockBond(solver, ID);
    }

    function test_pendingWithdrawalIsNotSlashable() public {
        vm.prank(address(escrow));
        registry.lockBond(solver, ID);
        vm.prank(solver);
        registry.requestWithdrawal(MIN_STAKE * 2 - BOND); // all free stake
        vm.prank(address(escrow));
        registry.slash(ID, user, ISolverRegistry.SlashReason.FailedToFill);
        vm.warp(block.timestamp + COOLDOWN);
        vm.prank(solver);
        registry.withdraw(); // full pending amount still withdrawable
        assertEq(usdc.balanceOf(address(registry)), 0);
    }
}
