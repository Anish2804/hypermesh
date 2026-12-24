// SPDX-License-Identifier: MIT
pragma solidity 0.8.39;

import {FlashArbRouter} from "../../src/defi/FlashArbRouter.sol";
import {FlashExecutor} from "../../src/defi/FlashExecutor.sol";
import {LiquidationVault} from "../../src/defi/LiquidationVault.sol";
import {IAavePool, IUniswapV2Pair, IWETH} from "../../src/interfaces/IVenues.sol";
import {IERC20} from "@openzeppelin/contracts/token/ERC20/IERC20.sol";
import {SafeERC20} from "@openzeppelin/contracts/token/ERC20/utils/SafeERC20.sol";
import {Test, console} from "forge-std/Test.sol";
import {IPoolManager} from "v4-core/interfaces/IPoolManager.sol";

interface IV2Factory {
    function getPair(address a, address b) external view returns (address);
}

interface IV3Factory {
    function getPool(address a, address b, uint24 fee) external view returns (address);
}

/// Mainnet contracts and state at a pinned block. SIMULATED: nothing is ever sent to mainnet.
contract DefiForkTest is Test {
    using SafeERC20 for IERC20;

    uint256 internal constant FORK_BLOCK = 26_564_000;

    // Uniswap/sdks, sdk-core/src/addresses.ts
    IPoolManager internal constant MANAGER =
        IPoolManager(0x000000000004444c5dc75cB358380D2e3dE08A90);
    IV2Factory internal constant V2 = IV2Factory(0x5C69bEe701ef814a2B6a3EDD4B1652CB9cc5aA6f);
    IV3Factory internal constant V3 = IV3Factory(0x1F98431c8aD98523631AE4a59f267346ea31F984);
    // bgd-labs/aave-address-book, AaveV3Ethereum.sol
    IAavePool internal constant AAVE = IAavePool(0x87870Bca3F3fD6335C3F4ce8392D69350B4fA4E2);
    address internal constant WETH = 0xC02aaA39b223FE8D0A0e5C4F27eAD9083C756Cc2;
    address internal constant USDC = 0xA0b86991c6218b36c1d19D4a2e9Eb0cE3606eB48;
    address internal constant USDT = 0xdAC17F958D2ee523a2206206994597C13D831ec7;

    /// aave-v3-origin, Errors.HealthFactorNotBelowThreshold()
    bytes4 internal constant HEALTH_FACTOR_NOT_BELOW_THRESHOLD = 0x930bb771;

    address internal owner = makeAddr("owner");

    /// Runs on recorded state, or on a live fork when ETH_RPC_URL is set. The exact profits below
    /// hold for both. `scripts/record-fork.py` makes the recording: every account and slot the
    /// tests read at that block.
    function setUp() public {
        string memory rpc = vm.envOr("ETH_RPC_URL", string(""));
        if (bytes(rpc).length > 0) {
            vm.createSelectFork(rpc, FORK_BLOCK);
        } else {
            _loadRecording("test/fixtures/mainnet-26564000.json");
            vm.roll(FORK_BLOCK);
            vm.warp(1_796_474_003);
        }
        // The contracts refuse to be deployed under mainnet's chain id.
        vm.chainId(31_337);
    }

    function _loadRecording(string memory path) internal {
        string memory json = vm.readFile(path);
        string[] memory accounts = vm.parseJsonKeys(json, "$");
        for (uint256 i = 0; i < accounts.length; ++i) {
            address account = vm.parseAddress(accounts[i]);
            string memory at = string.concat("$.", accounts[i]);
            vm.etch(account, vm.parseJsonBytes(json, string.concat(at, ".code")));
            vm.deal(account, vm.parseJsonUint(json, string.concat(at, ".balance")));
            vm.setNonceUnsafe(account, uint64(vm.parseJsonUint(json, string.concat(at, ".nonce"))));
            string memory storageAt = string.concat(at, ".storage");
            string[] memory slots = vm.parseJsonKeys(json, storageAt);
            for (uint256 j = 0; j < slots.length; ++j) {
                bytes32 value = vm.parseJsonBytes32(json, string.concat(storageAt, ".", slots[j]));
                vm.store(account, vm.parseBytes32(slots[j]), value);
            }
        }
    }

    function _hop(FlashExecutor.Venue venue, address pool, address out)
        internal
        pure
        returns (FlashExecutor.Hop memory hop)
    {
        hop.venue = venue;
        hop.pool = pool;
        hop.tokenOut = out;
        // Of the four standard hookless v4 keys, this one has the most liquidity at this block for
        // both ETH/USDC and ETH/USDT (StateView.getLiquidity).
        hop.fee = 3000;
        hop.tickSpacing = 60;
        hop.nativeEth = true;
    }

    /// INDUCED opportunity (ADR-0015): a test account moves the price of the v2 pair with its own
    /// 200 WETH. There is no victim; the loss is the test account's.
    function _induce(address pair) internal {
        address whale = makeAddr("test account");
        deal(WETH, whale, 200e18);
        (uint256 reserve0, uint256 reserve1,) = IUniswapV2Pair(pair).getReserves();
        (uint256 reserveIn, uint256 reserveOut) =
            WETH < USDC ? (reserve0, reserve1) : (reserve1, reserve0);
        uint256 inWithFee = 200e18 * 997;
        uint256 out = inWithFee * reserveOut / (reserveIn * 1000 + inWithFee);
        vm.startPrank(whale);
        IERC20(WETH).safeTransfer(pair, 200e18);
        IUniswapV2Pair(pair).swap(WETH < USDC ? 0 : out, WETH < USDC ? out : 0, whale, "");
        vm.stopPrank();
    }

    function _arbitrage(FlashExecutor.Hop memory sellSide, uint256 expected) internal {
        address pair = V2.getPair(WETH, USDC);
        FlashArbRouter router = new FlashArbRouter(owner, MANAGER, IWETH(WETH));
        FlashExecutor.Hop[] memory hops = new FlashExecutor.Hop[](2);
        // WETH is now cheap on v2: buy it there and sell it on the other venue.
        hops[0] = _hop(FlashExecutor.Venue.UniswapV2, pair, WETH);
        hops[1] = sellSide;

        // Before the price moved there is nothing to take.
        uint256 snapshot = vm.snapshotState();
        vm.prank(owner);
        vm.expectPartialRevert(FlashExecutor.Loss.selector);
        router.arbitrage(USDC, 100_000e6, hops, 0, block.timestamp);
        vm.revertToState(snapshot);

        _induce(pair);
        vm.prank(owner);
        uint256 profit = router.arbitrage(USDC, 100_000e6, hops, 1e6, block.timestamp);
        assertEq(IERC20(USDC).balanceOf(owner), profit);
        assertEq(IERC20(USDC).balanceOf(address(router)), 0);
        assertEq(profit, expected);
        console.log("SIMULATED, induced: USDC profit (6 decimals)", profit);
    }

    function test_fork_arbitrageV2ToV3() public {
        address pool = V3.getPool(WETH, USDC, 500);
        _arbitrage(_hop(FlashExecutor.Venue.UniswapV3, pool, USDC), 5_489_377_654);
    }

    function test_fork_arbitrageV2ToV4() public {
        _arbitrage(_hop(FlashExecutor.Venue.UniswapV4, address(0), USDC), 1_375_911_503);
    }

    /// A real position that was liquidated on mainnet in the next block, 26,564,001.
    function _liquidate(FlashExecutor.Hop memory sale, uint256 expected) internal {
        address borrower = 0x4DB7819dd865cB05793b2Aaa1D9c10EF7A7e2565;
        (, uint256 debtBefore,,,, uint256 health) = AAVE.getUserAccountData(borrower);
        assertLt(health, 1e18, "not liquidatable");

        LiquidationVault vault = new LiquidationVault(owner, MANAGER, IWETH(WETH), AAVE);
        FlashExecutor.Hop[] memory hops = new FlashExecutor.Hop[](1);
        hops[0] = sale;
        vm.prank(owner);
        uint256 profit = vault.liquidate(WETH, USDT, borrower, 10_000e6, hops, 1e6, block.timestamp);

        (, uint256 debtAfter,,,,) = AAVE.getUserAccountData(borrower);
        assertLt(debtAfter, debtBefore);
        assertEq(IERC20(USDT).balanceOf(owner), profit);
        assertEq(IERC20(USDT).balanceOf(address(vault)), 0);
        assertEq(IERC20(WETH).balanceOf(address(vault)), 0);
        assertEq(profit, expected);
        console.log("SIMULATED, real position: USDT profit (6 decimals)", profit);
    }

    function test_fork_liquidationSoldOnV3() public {
        address pool = V3.getPool(WETH, USDT, 500);
        _liquidate(_hop(FlashExecutor.Venue.UniswapV3, pool, USDT), 371_788_475);
    }

    function test_fork_liquidationSoldOnV4() public {
        _liquidate(_hop(FlashExecutor.Venue.UniswapV4, address(0), USDT), 299_404_811);
    }

    /// Aave itself rejects healthy positions, so a wrong target costs only gas.
    function test_fork_healthyPositionReverts() public {
        LiquidationVault vault = new LiquidationVault(owner, MANAGER, IWETH(WETH), AAVE);
        FlashExecutor.Hop[] memory hops = new FlashExecutor.Hop[](1);
        hops[0] = _hop(FlashExecutor.Venue.UniswapV4, address(0), USDT);
        vm.prank(owner);
        vm.expectRevert(HEALTH_FACTOR_NOT_BELOW_THRESHOLD);
        vault.liquidate(WETH, USDT, makeAddr("nobody"), 1e6, hops, 0, block.timestamp);
    }
}
