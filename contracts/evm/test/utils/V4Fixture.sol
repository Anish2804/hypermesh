// SPDX-License-Identifier: MIT
pragma solidity 0.8.39;

import {IERC20} from "@openzeppelin/contracts/token/ERC20/IERC20.sol";
import {Test} from "forge-std/Test.sol";
import {IPoolManager} from "v4-core/interfaces/IPoolManager.sol";
import {IUnlockCallback} from "v4-core/interfaces/callback/IUnlockCallback.sol";
import {BalanceDelta} from "v4-core/types/BalanceDelta.sol";
import {Currency} from "v4-core/types/Currency.sol";
import {PoolKey} from "v4-core/types/PoolKey.sol";

/// @dev Swaps and adds liquidity for tests. Pays with its own balance.
contract V4Actor is IUnlockCallback {
    IPoolManager private immutable manager;

    constructor(IPoolManager manager_) {
        manager = manager_;
    }

    receive() external payable {}

    function addLiquidity(PoolKey memory key, int24 lower, int24 upper, int256 liquidity) external {
        manager.unlock(abi.encode(true, key, lower, upper, liquidity));
    }

    /// @dev Exact input. Returns the swap's deltas.
    function swap(PoolKey memory key, bool zeroForOne, uint256 amountIn)
        external
        returns (BalanceDelta)
    {
        bytes memory result = manager.unlock(
            abi.encode(
                false, key, int24(0), int24(zeroForOne ? int8(1) : int8(0)), int256(amountIn)
            )
        );
        return abi.decode(result, (BalanceDelta));
    }

    function unlockCallback(bytes calldata raw) external returns (bytes memory) {
        (bool add, PoolKey memory key, int24 a, int24 b, int256 amount) =
            abi.decode(raw, (bool, PoolKey, int24, int24, int256));
        BalanceDelta delta;
        if (add) {
            (delta,) = manager.modifyLiquidity(
                key, IPoolManager.ModifyLiquidityParams(a, b, amount, 0), ""
            );
        } else {
            bool zeroForOne = b == 1;
            uint160 limit = zeroForOne
                ? 4_295_128_740
                : 1_461_446_703_485_210_103_287_273_052_203_988_822_378_723_970_341;
            delta = manager.swap(key, IPoolManager.SwapParams(zeroForOne, -amount, limit), "");
        }
        _resolve(key.currency0, delta.amount0());
        _resolve(key.currency1, delta.amount1());
        return abi.encode(delta);
    }

    function _resolve(Currency currency, int128 delta) private {
        if (delta > 0) manager.take(currency, address(this), uint128(delta));
        if (delta >= 0) return;
        uint256 owed = uint128(-delta);
        manager.sync(currency);
        if (Currency.unwrap(currency) == address(0)) {
            manager.settle{value: owed}();
        } else {
            IERC20(Currency.unwrap(currency)).transfer(address(manager), owed);
            manager.settle();
        }
    }
}

/// @dev The PoolManager as deployed on Ethereum mainnet, so that tests need no second compiler.
abstract contract V4Fixture is Test {
    /// Uniswap/sdks, sdk-core/src/addresses.ts. The code embeds its own address (NoDelegateCall),
    /// so it only works here.
    IPoolManager internal constant MANAGER =
        IPoolManager(0x000000000004444c5dc75cB358380D2e3dE08A90);
    /// Hash of eth_getCode at mainnet block 26,564,000.
    bytes32 private constant CODE_HASH =
        0x785f1014552b7ce7d5fb7d0c970ca60edee94fd00425d7ca21609acac7ce1293;
    uint160 internal constant PRICE_ONE = 1 << 96;

    function _installPoolManager() internal {
        string memory text = vm.readFile("test/fixtures/PoolManager.runtime.hex");
        vm.etch(address(MANAGER), vm.parseBytes(vm.trim(text)));
        require(address(MANAGER).codehash == CODE_HASH, "wrong PoolManager code");
    }
}
