// SPDX-License-Identifier: MIT
pragma solidity 0.8.39;

import {VolatilityFeeHook} from "../../src/defi/VolatilityFeeHook.sol";
import {MockERC20} from "../../src/mocks/MockERC20.sol";
import {V4Actor, V4Fixture} from "../utils/V4Fixture.sol";
import {IHooks} from "v4-core/interfaces/IHooks.sol";
import {IPoolManager} from "v4-core/interfaces/IPoolManager.sol";
import {Hooks} from "v4-core/libraries/Hooks.sol";
import {LPFeeLibrary} from "v4-core/libraries/LPFeeLibrary.sol";
import {BalanceDelta} from "v4-core/types/BalanceDelta.sol";
import {Currency} from "v4-core/types/Currency.sol";
import {PoolKey} from "v4-core/types/PoolKey.sol";

contract VolatilityFeeHookTest is V4Fixture {
    VolatilityFeeHook internal hook;
    V4Actor internal actor;
    PoolKey internal key;

    function setUp() public {
        vm.warp(1_800_000_000);
        _installPoolManager();
        address target = address(
            uint160(uint256(keccak256("hook")) & ~uint256(Hooks.ALL_HOOK_MASK))
                | Hooks.BEFORE_INITIALIZE_FLAG | Hooks.BEFORE_SWAP_FLAG
        );
        deployCodeTo("VolatilityFeeHook.sol", abi.encode(MANAGER), target);
        hook = VolatilityFeeHook(target);
        actor = new V4Actor(MANAGER);
        address a = address(new MockERC20("A", "A", 18));
        address b = address(new MockERC20("B", "B", 18));
        MockERC20(a).mint(address(actor), 1e30);
        MockERC20(b).mint(address(actor), 1e30);
        if (a > b) (a, b) = (b, a);
        key = PoolKey(
            Currency.wrap(a), Currency.wrap(b), LPFeeLibrary.DYNAMIC_FEE_FLAG, 60, IHooks(target)
        );
        MANAGER.initialize(key, PRICE_ONE);
        actor.addLiquidity(key, -60_000, 60_000, 1e24);
    }

    function _swap(bool zeroForOne, uint256 amount) internal returns (BalanceDelta) {
        return actor.swap(key, zeroForOne, amount);
    }

    /// With via_ir, `block.timestamp` is read once per function, so it misses earlier warps.
    function _wait(uint256 time) internal {
        vm.warp(vm.getBlockTimestamp() + time);
    }

    function test_calmPoolChargesBaseFee() public {
        assertEq(hook.currentFee(key), 500);
        BalanceDelta delta = _swap(true, 1e18);
        // 1e18 less 0.05%, and a price impact of 1e18 / 1e24.
        assertApproxEqAbs(uint128(delta.amount1()), 0.9995e18, 1e13);
    }

    function test_movementRaisesTheFeeWithinTheBlockAndForBothDirections() public {
        _swap(true, 1e22);
        uint24 fee = hook.currentFee(key);
        // The price moved about 1%: 2 * 1e22 / 1e24 = 2%, so roughly 199 ticks.
        assertApproxEqAbs(fee, 500 + 25 * 199, 50);
        uint256 out = uint128(_swap(false, 1e18).amount0());
        uint256 withoutFee = 1.0201e18;
        assertApproxEqRel(out, withoutFee * (1e6 - fee) / 1e6, 0.001e18);
    }

    function test_feeIsCapped() public {
        _swap(true, 2e23);
        assertEq(hook.currentFee(key), hook.MAX_FEE());
    }

    function test_feeDecaysToBase() public {
        _swap(true, 1e22);
        uint24 start = hook.currentFee(key);
        _wait(5 minutes);
        assertApproxEqAbs(hook.currentFee(key), 500 + (start - 500) / 2, 25);
        _wait(5 minutes);
        assertEq(hook.currentFee(key), 500);
    }

    /// Without swaps in between, reading the fee must predict the fee that is charged.
    function testFuzz_feeStaysInBoundsAndMatchesTheQuote(uint96[8] memory sizes, uint256 seed)
        public
    {
        for (uint256 i = 0; i < sizes.length; ++i) {
            uint256 random = uint256(keccak256(abi.encode(seed, i)));
            _wait(random % 400);
            uint24 quoted = hook.currentFee(key);
            assertGe(quoted, hook.BASE_FEE());
            assertLe(quoted, hook.MAX_FEE());
            uint256 snapshot = vm.snapshotState();
            vm.prank(address(MANAGER));
            (,, uint24 charged) =
                hook.beforeSwap(address(0), key, IPoolManager.SwapParams(true, -1, 0), "");
            vm.revertToState(snapshot);
            assertEq(charged, quoted | LPFeeLibrary.OVERRIDE_FEE_FLAG);
            _swap(random >> 128 & 1 == 0, bound(sizes[i], 1e6, 1e23));
        }
    }

    function test_rejectsStaticFee() public {
        key.fee = 3000;
        vm.expectRevert();
        MANAGER.initialize(key, PRICE_ONE);
        vm.prank(address(MANAGER));
        vm.expectRevert(VolatilityFeeHook.NotDynamicFee.selector);
        hook.beforeInitialize(address(0), key, 0);
    }

    function test_onlyPoolManagerCanCall() public {
        bytes memory expected =
            abi.encodeWithSelector(VolatilityFeeHook.NotPoolManager.selector, address(this));
        vm.expectRevert(expected);
        hook.beforeInitialize(address(0), key, 0);
        vm.expectRevert(expected);
        hook.beforeSwap(address(0), key, IPoolManager.SwapParams(true, -1, 0), "");
    }

    function test_rejectsAddressWithOtherPermissions() public {
        vm.expectRevert();
        new VolatilityFeeHook(MANAGER);
    }
}
