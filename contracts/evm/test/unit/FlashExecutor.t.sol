// SPDX-License-Identifier: MIT
pragma solidity 0.8.39;

import {FlashArbRouter} from "../../src/defi/FlashArbRouter.sol";
import {FlashExecutor} from "../../src/defi/FlashExecutor.sol";
import {LiquidationVault} from "../../src/defi/LiquidationVault.sol";
import {IAavePool, IWETH} from "../../src/interfaces/IVenues.sol";
import {MockERC20} from "../../src/mocks/MockERC20.sol";
import {MockAave, MockV2Pair, MockV3Pool} from "../utils/MockVenues.sol";
import {V4Actor, V4Fixture} from "../utils/V4Fixture.sol";
import {Ownable} from "@openzeppelin/contracts/access/Ownable.sol";
import {IHooks} from "v4-core/interfaces/IHooks.sol";
import {Currency} from "v4-core/types/Currency.sol";
import {PoolKey} from "v4-core/types/PoolKey.sol";

contract MockWETH is MockERC20("WETH", "WETH", 18) {
    function deposit() external payable {
        _mint(msg.sender, msg.value);
    }

    function withdraw(uint256 amount) external {
        _burn(msg.sender, amount);
        (bool ok,) = msg.sender.call{value: amount}("");
        require(ok);
    }
}

/// Real PoolManager; the other venues are mocks. test/fork runs against the real ones.
contract FlashExecutorTest is V4Fixture {
    address internal owner = makeAddr("owner");
    MockWETH internal weth;
    MockERC20 internal usd;
    FlashArbRouter internal router;
    LiquidationVault internal vault;
    MockAave internal aave;
    MockV2Pair internal pair;
    MockV3Pool internal pool;
    PoolKey internal ethKey;
    PoolKey internal tokenKey;

    function setUp() public {
        vm.warp(1_800_000_000);
        _installPoolManager();
        weth = new MockWETH();
        usd = new MockERC20("USD", "USD", 18);
        aave = new MockAave();
        router = new FlashArbRouter(owner, MANAGER, IWETH(address(weth)));
        vault = new LiquidationVault(owner, MANAGER, IWETH(address(weth)), IAavePool(address(aave)));

        // All venues start at 1:1.
        pair = new MockV2Pair(address(weth), address(usd));
        weth.mint(address(pair), 1000e18);
        usd.mint(address(pair), 1000e18);
        pair.sync();
        pool = new MockV3Pool(address(weth), address(usd), 1e18);
        weth.mint(address(pool), 1000e18);
        usd.mint(address(pool), 1000e18);
        weth.mint(address(aave), 1000e18);
        usd.mint(address(aave), 1000e18);

        V4Actor actor = new V4Actor(MANAGER);
        weth.mint(address(actor), 1e24);
        usd.mint(address(actor), 1e24);
        vm.deal(address(actor), 1e24);
        // Backs WETH minted without a deposit.
        vm.deal(address(weth), 1e24);
        ethKey = PoolKey(
            Currency.wrap(address(0)), Currency.wrap(address(usd)), 500, 10, IHooks(address(0))
        );
        (address a, address b) = address(weth) < address(usd)
            ? (address(weth), address(usd))
            : (address(usd), address(weth));
        tokenKey = PoolKey(Currency.wrap(a), Currency.wrap(b), 500, 10, IHooks(address(0)));
        MANAGER.initialize(ethKey, PRICE_ONE);
        MANAGER.initialize(tokenKey, PRICE_ONE);
        actor.addLiquidity(ethKey, -6000, 6000, 1e22);
        actor.addLiquidity(tokenKey, -6000, 6000, 1e22);
    }

    function _hop(FlashExecutor.Venue venue, address at, address out)
        internal
        pure
        returns (FlashExecutor.Hop memory hop)
    {
        hop.venue = venue;
        hop.pool = at;
        hop.tokenOut = out;
        hop.fee = 500;
        hop.tickSpacing = 10;
    }

    function _path(FlashExecutor.Hop memory a, FlashExecutor.Hop memory b)
        internal
        pure
        returns (FlashExecutor.Hop[] memory hops)
    {
        hops = new FlashExecutor.Hop[](2);
        (hops[0], hops[1]) = (a, b);
    }

    function _v2(address out) internal view returns (FlashExecutor.Hop memory) {
        return _hop(FlashExecutor.Venue.UniswapV2, address(pair), out);
    }

    function _v3(address out) internal view returns (FlashExecutor.Hop memory) {
        return _hop(FlashExecutor.Venue.UniswapV3, address(pool), out);
    }

    function _v4(address out, bool nativeEth) internal pure returns (FlashExecutor.Hop memory hop) {
        hop = _hop(FlashExecutor.Venue.UniswapV4, address(0), out);
        hop.nativeEth = nativeEth;
    }

    /// Makes WETH worth 1.1 USD on the v2 pair.
    function _moveV2() internal {
        usd.mint(address(pair), 100e18);
        pair.sync();
    }

    function _assertEmpty(address executor) internal view {
        assertEq(weth.balanceOf(executor), 0);
        assertEq(usd.balanceOf(executor), 0);
        assertEq(executor.balance, 0);
    }

    function _arb(address token, uint256 amount, FlashExecutor.Hop[] memory hops)
        internal
        returns (uint256 profit)
    {
        vm.prank(owner);
        profit = router.arbitrage(token, amount, hops, 1, block.timestamp);
        assertEq(MockERC20(token).balanceOf(owner), profit);
        assertGt(profit, 0);
        _assertEmpty(address(router));
    }

    function test_arbitrage_v2ToV3() public {
        _moveV2();
        _arb(address(weth), 10e18, _path(_v2(address(usd)), _v3(address(weth))));
    }

    function test_arbitrage_v3ToV2() public {
        _moveV2();
        _arb(address(usd), 10e18, _path(_v3(address(weth)), _v2(address(usd))));
    }

    function test_arbitrage_throughV4WithNativeEthAndWithTokens() public {
        _moveV2();
        uint256 snapshot = vm.snapshotState();
        for (uint256 i = 0; i < 2; ++i) {
            bool nativeEth = i == 0;
            _arb(address(weth), 10e18, _path(_v2(address(usd)), _v4(address(weth), nativeEth)));
            vm.revertToState(snapshot);
            _arb(address(usd), 10e18, _path(_v4(address(weth), nativeEth), _v2(address(usd))));
            vm.revertToState(snapshot);
        }
    }

    function test_arbitrage_revertsWithoutProfit() public {
        FlashExecutor.Hop[] memory hops = _path(_v2(address(usd)), _v3(address(weth)));
        // At equal prices the fee makes a loss.
        vm.prank(owner);
        vm.expectPartialRevert(FlashExecutor.Loss.selector);
        router.arbitrage(address(weth), 10e18, hops, 0, block.timestamp);
    }

    function test_arbitrage_revertsBelowTheRequiredProfit() public {
        _moveV2();
        FlashExecutor.Hop[] memory hops = _path(_v2(address(usd)), _v3(address(weth)));
        uint256 snapshot = vm.snapshotState();
        uint256 profit = _arb(address(weth), 10e18, hops);
        vm.revertToState(snapshot);
        vm.prank(owner);
        vm.expectRevert(
            abi.encodeWithSelector(FlashExecutor.InsufficientProfit.selector, profit + 1, profit)
        );
        router.arbitrage(address(weth), 10e18, hops, profit + 1, block.timestamp);
    }

    /// A break-even trade is not worth its gas, even with a minimum of zero.
    function test_zeroProfitReverts() public {
        vm.prank(owner);
        vm.expectRevert(abi.encodeWithSelector(FlashExecutor.InsufficientProfit.selector, 0, 0));
        router.arbitrage(address(weth), 10e18, new FlashExecutor.Hop[](0), 0, block.timestamp);
    }

    /// Tokens sent by mistake must neither hide a loss nor count as profit.
    function test_strayTokensAreNotProfit() public {
        weth.mint(address(router), 5e18);
        vm.prank(owner);
        vm.expectRevert(abi.encodeWithSelector(FlashExecutor.InsufficientProfit.selector, 0, 0));
        router.arbitrage(
            address(weth), 10e18, _path(_v2(address(usd)), _v3(address(weth))), 0, block.timestamp
        );
    }

    /// Whatever the prices are, the owner gains or nothing happens.
    function testFuzz_profitOrRevert(uint256 price, uint256 amount, bool viaV2First) public {
        price = bound(price, 0.5e18, 2e18);
        amount = bound(amount, 1, 200e18);
        pool = new MockV3Pool(address(weth), address(usd), price);
        weth.mint(address(pool), 1000e18);
        usd.mint(address(pool), 1000e18);
        FlashExecutor.Hop[] memory hops = viaV2First
            ? _path(_v2(address(usd)), _v3(address(weth)))
            : _path(_v3(address(usd)), _v2(address(weth)));
        uint256 lent = weth.balanceOf(address(MANAGER));
        vm.prank(owner);
        try router.arbitrage(address(weth), amount, hops, 0, block.timestamp) returns (
            uint256 profit
        ) {
            assertGt(profit, 0);
            assertEq(weth.balanceOf(owner), profit);
        } catch {
            assertEq(weth.balanceOf(owner), 0);
        }
        assertEq(weth.balanceOf(address(MANAGER)), lent);
        _assertEmpty(address(router));
    }

    function test_accessAndCallbacks() public {
        FlashExecutor.Hop[] memory hops = new FlashExecutor.Hop[](0);
        bytes memory notOwner =
            abi.encodeWithSelector(Ownable.OwnableUnauthorizedAccount.selector, address(this));
        vm.expectRevert(notOwner);
        router.arbitrage(address(weth), 1, hops, 0, block.timestamp);
        vm.expectRevert(notOwner);
        vault.liquidate(address(weth), address(usd), owner, 1, hops, 0, block.timestamp);
        vm.expectRevert(
            abi.encodeWithSelector(FlashExecutor.NotPoolManager.selector, address(this))
        );
        router.unlockCallback("");
        vm.expectRevert(
            abi.encodeWithSelector(FlashExecutor.UnexpectedCallback.selector, address(this))
        );
        router.uniswapV3SwapCallback(1, 0, abi.encode(address(weth)));
        vm.expectRevert(
            abi.encodeWithSelector(FlashExecutor.UnexpectedEther.selector, address(this))
        );
        payable(address(router)).transfer(1);
        vm.prank(owner);
        vm.expectRevert(abi.encodeWithSelector(FlashExecutor.Expired.selector, block.timestamp - 1));
        router.arbitrage(address(weth), 1, hops, 0, block.timestamp - 1);
    }

    function test_v3PoolCannotCollectTwice() public {
        _moveV2();
        pool.setCallsBackTwice();
        vm.prank(owner);
        vm.expectRevert(
            abi.encodeWithSelector(FlashExecutor.UnexpectedCallback.selector, address(pool))
        );
        router.arbitrage(
            address(weth), 10e18, _path(_v2(address(usd)), _v3(address(weth))), 0, block.timestamp
        );
    }

    function test_pathMustEndInTheBorrowedToken() public {
        FlashExecutor.Hop[] memory hops = new FlashExecutor.Hop[](1);
        hops[0] = _v2(address(usd));
        vm.prank(owner);
        vm.expectRevert(
            abi.encodeWithSelector(
                FlashExecutor.WrongEndToken.selector, address(weth), address(usd)
            )
        );
        router.arbitrage(address(weth), 1e18, hops, 0, block.timestamp);
    }

    function test_mainnetIsForbidden() public {
        vm.chainId(1);
        vm.expectRevert(FlashExecutor.MainnetForbidden.selector);
        new FlashArbRouter(owner, MANAGER, IWETH(address(weth)));
    }

    function _liquidate(address collateral, FlashExecutor.Hop[] memory hops)
        internal
        returns (uint256)
    {
        vm.prank(owner);
        return vault.liquidate(collateral, address(usd), owner, 10e18, hops, 0, block.timestamp);
    }

    function test_liquidate_sellsCollateralAndKeepsTheBonus() public {
        FlashExecutor.Hop[] memory hops = new FlashExecutor.Hop[](1);
        hops[0] = _v3(address(usd));
        assertEq(_liquidate(address(weth), hops), 0.5e18);
        assertEq(usd.balanceOf(owner), 0.5e18);
        _assertEmpty(address(vault));
    }

    function test_liquidate_returnsUnusedDebtAndClearsTheAllowance() public {
        aave.set(4e18, 5);
        FlashExecutor.Hop[] memory hops = new FlashExecutor.Hop[](1);
        hops[0] = _v3(address(usd));
        assertEq(_liquidate(address(weth), hops), 0.2e18);
        assertEq(usd.allowance(address(vault), address(aave)), 0);
    }

    function test_liquidate_sameAssetNeedsNoSwap() public {
        assertEq(_liquidate(address(usd), new FlashExecutor.Hop[](0)), 0.5e18);
    }

    function test_liquidate_revertsWhenTheSaleEatsTheBonus() public {
        aave.set(type(uint256).max, 0);
        FlashExecutor.Hop[] memory hops = new FlashExecutor.Hop[](1);
        hops[0] = _v2(address(usd));
        vm.expectPartialRevert(FlashExecutor.Loss.selector);
        _liquidate(address(weth), hops);
    }
}
