// SPDX-License-Identifier: MIT
pragma solidity 0.8.39;

import {IUniswapV2Pair, IUniswapV3Pool, IWETH} from "../interfaces/IVenues.sol";
import {Ownable, Ownable2Step} from "@openzeppelin/contracts/access/Ownable2Step.sol";
import {IERC20} from "@openzeppelin/contracts/token/ERC20/IERC20.sol";
import {SafeERC20} from "@openzeppelin/contracts/token/ERC20/utils/SafeERC20.sol";
import {SafeCast} from "@openzeppelin/contracts/utils/math/SafeCast.sol";
import {IHooks} from "v4-core/interfaces/IHooks.sol";
import {IPoolManager} from "v4-core/interfaces/IPoolManager.sol";
import {IUnlockCallback} from "v4-core/interfaces/callback/IUnlockCallback.sol";
import {TickMath} from "v4-core/libraries/TickMath.sol";
import {BalanceDelta} from "v4-core/types/BalanceDelta.sol";
import {Currency} from "v4-core/types/Currency.sol";
import {PoolKey} from "v4-core/types/PoolKey.sol";

/// @title FlashExecutor
/// @notice Borrows a token from the Uniswap v4 PoolManager, lets the child contract use it, repays
///         it, and sends what is left to the owner, or reverts.
/// @dev The PoolManager charges nothing for tokens taken and returned within one `unlock`.
///      The contract is meant to hold nothing between transactions. Only the owner can start an
///      execution, and only with the venues below: there are no arbitrary calls.
// calls-loop: the owner chooses the hops, and one failing hop must undo everything.
// unused-return: `settle` returns what was paid, `unlock` nothing, `getReserves` a timestamp.
// forge-lint: disable-start(calls-loop, unused-return)
abstract contract FlashExecutor is Ownable2Step, IUnlockCallback {
    using SafeERC20 for IERC20;

    enum Venue {
        UniswapV2,
        UniswapV3,
        UniswapV4
    }

    /// @notice One swap. The input is the whole output of the previous hop.
    struct Hop {
        Venue venue;
        /// v2 pair or v3 pool. Unused for v4.
        address pool;
        address tokenOut;
        /// The rest is the v4 pool key.
        uint24 fee;
        int24 tickSpacing;
        address hooks;
        /// The v4 pool trades ETH, not WETH. WETH is unwrapped or wrapped around the swap.
        bool nativeEth;
    }

    error MainnetForbidden();
    error Expired(uint256 deadline);
    error NotPoolManager(address caller);
    error UnexpectedCallback(address caller);
    error UnexpectedEther(address sender);
    error WrongEndToken(address expected, address actual);
    error Loss(uint256 borrowed, uint256 left);
    error InsufficientProfit(uint256 required, uint256 actual);

    event Executed(address indexed token, uint256 borrowed, uint256 profit);

    /// @notice Uniswap v4 PoolManager: flash liquidity and v4 swaps.
    IPoolManager public immutable POOL_MANAGER;
    /// @notice Wrapped ether.
    IWETH public immutable WETH;

    /// @dev The v3 pool that may call back right now.
    address private transient activePool;

    /// @dev Refuses to exist on Ethereum mainnet (ADR-0001). Forks run under another chain id.
    constructor(address owner_, IPoolManager poolManager, IWETH weth) Ownable(owner_) {
        if (block.chainid == 1) revert MainnetForbidden();
        POOL_MANAGER = poolManager;
        WETH = weth;
    }

    /// @dev Only unwrapping WETH and taking ETH out of the PoolManager may send ether here.
    receive() external payable {
        if (msg.sender != address(WETH) && msg.sender != address(POOL_MANAGER)) {
            revert UnexpectedEther(msg.sender);
        }
    }

    /// @dev Uses `amount` of `token`, held by this contract, and must end with more of it.
    function _useFunds(address token, uint256 amount, bytes memory data) internal virtual;

    /// @dev Borrows, runs `_useFunds`, repays, and pays the profit to the owner.
    function _execute(
        address token,
        uint256 amount,
        uint256 minProfit,
        uint256 deadline,
        bytes memory data
    ) internal returns (uint256 profit) {
        // Including the current block: a transaction that waited too long must not trade.
        if (block.timestamp > deadline) revert Expired(deadline);
        uint256 balanceBefore = IERC20(token).balanceOf(address(this));
        // slither-disable-next-line unused-return,reentrancy-balance
        POOL_MANAGER.unlock(abi.encode(token, amount, data));
        uint256 balanceAfter = IERC20(token).balanceOf(address(this));
        profit = balanceAfter > balanceBefore ? balanceAfter - balanceBefore : 0;
        // slither-disable-next-line incorrect-equality
        if (profit < minProfit || profit == 0) revert InsufficientProfit(minProfit, profit);
        // forge-lint: disable-next-line(reentrancy-events)
        emit Executed(token, amount, profit);
        IERC20(token).safeTransfer(owner(), profit);
    }

    /// @inheritdoc IUnlockCallback
    /// @dev The PoolManager only calls back whoever called `unlock`, so the data is our own.
    function unlockCallback(bytes calldata raw) external returns (bytes memory) {
        if (msg.sender != address(POOL_MANAGER)) revert NotPoolManager(msg.sender);
        (address token, uint256 amount, bytes memory data) =
            abi.decode(raw, (address, uint256, bytes));
        POOL_MANAGER.take(Currency.wrap(token), address(this), amount);
        _useFunds(token, amount, data);
        // Checked here because some tokens (USDT) burn all remaining gas on a failed transfer.
        uint256 left = IERC20(token).balanceOf(address(this));
        if (left < amount) revert Loss(amount, left);
        _settle(token, amount);
        return "";
    }

    /// @notice Pays a v3 pool in the middle of a swap this contract started.
    function uniswapV3SwapCallback(int256 delta0, int256 delta1, bytes calldata data) external {
        if (msg.sender != activePool) revert UnexpectedCallback(msg.sender);
        // forge-lint: disable-next-line(missing-events-access-control)
        activePool = address(0);
        // One side is positive: what the pool is owed.
        // forge-lint: disable-next-line(unsafe-typecast)
        uint256 owed = uint256(delta0 > 0 ? delta0 : delta1);
        IERC20(abi.decode(data, (address))).safeTransfer(msg.sender, owed);
    }

    /// @dev Swaps all of `amount` along `hops`, which must end in `expectedEnd`.
    function _swap(address tokenIn, uint256 amount, Hop[] memory hops, address expectedEnd)
        internal
        returns (uint256)
    {
        for (uint256 i = 0; i < hops.length; ++i) {
            Hop memory hop = hops[i];
            if (hop.venue == Venue.UniswapV2) {
                amount = _swapV2(hop, tokenIn, amount);
            } else if (hop.venue == Venue.UniswapV3) {
                amount = _swapV3(hop, tokenIn, amount);
            } else {
                amount = _swapV4(hop, tokenIn, amount);
            }
            tokenIn = hop.tokenOut;
        }
        if (tokenIn != expectedEnd) revert WrongEndToken(expectedEnd, tokenIn);
        return amount;
    }

    function _swapV2(Hop memory hop, address tokenIn, uint256 amountIn)
        private
        returns (uint256 amountOut)
    {
        IUniswapV2Pair pair = IUniswapV2Pair(hop.pool);
        // slither-disable-next-line unused-return
        (uint256 reserveIn, uint256 reserveOut,) = pair.getReserves();
        bool zeroForOne = tokenIn < hop.tokenOut;
        if (!zeroForOne) (reserveIn, reserveOut) = (reserveOut, reserveIn);
        uint256 inWithFee = amountIn * 997;
        amountOut = inWithFee * reserveOut / (reserveIn * 1000 + inWithFee);
        IERC20(tokenIn).safeTransfer(hop.pool, amountIn);
        pair.swap(zeroForOne ? 0 : amountOut, zeroForOne ? amountOut : 0, address(this), "");
    }

    function _swapV3(Hop memory hop, address tokenIn, uint256 amountIn) private returns (uint256) {
        bool zeroForOne = tokenIn < hop.tokenOut;
        // forge-lint: disable-next-line(missing-events-access-control)
        activePool = hop.pool;
        (int256 delta0, int256 delta1) = IUniswapV3Pool(hop.pool)
            .swap(
                address(this),
                zeroForOne,
                _signed(amountIn),
                _priceLimit(zeroForOne),
                abi.encode(tokenIn)
            );
        // The output side is negative.
        // forge-lint: disable-next-line(unsafe-typecast)
        return uint256(-(zeroForOne ? delta1 : delta0));
    }

    function _swapV4(Hop memory hop, address tokenIn, uint256 amountIn) private returns (uint256) {
        address currencyIn = hop.nativeEth && tokenIn == address(WETH) ? address(0) : tokenIn;
        address currencyOut =
            hop.nativeEth && hop.tokenOut == address(WETH) ? address(0) : hop.tokenOut;
        bool zeroForOne = currencyIn < currencyOut;
        PoolKey memory key = PoolKey({
            currency0: Currency.wrap(zeroForOne ? currencyIn : currencyOut),
            currency1: Currency.wrap(zeroForOne ? currencyOut : currencyIn),
            fee: hop.fee,
            tickSpacing: hop.tickSpacing,
            hooks: IHooks(hop.hooks)
        });
        BalanceDelta delta = POOL_MANAGER.swap(
            key,
            IPoolManager.SwapParams(zeroForOne, -_signed(amountIn), _priceLimit(zeroForOne)),
            ""
        );
        // Positive is owed to us, negative is what the pool used of the input.
        int128 outSide = zeroForOne ? delta.amount1() : delta.amount0();
        int128 inSide = zeroForOne ? delta.amount0() : delta.amount1();
        // forge-lint: disable-start(unsafe-typecast)
        uint256 amountOut = uint256(uint128(outSide));
        uint256 used = uint256(uint128(-inSide));
        // forge-lint: disable-end(unsafe-typecast)
        if (currencyIn == address(0)) {
            WETH.withdraw(used);
            // slither-disable-next-line unused-return
            POOL_MANAGER.settle{value: used}();
        } else {
            _settle(currencyIn, used);
        }
        POOL_MANAGER.take(Currency.wrap(currencyOut), address(this), amountOut);
        if (currencyOut == address(0)) WETH.deposit{value: amountOut}();
        return amountOut;
    }

    /// @dev Pays the PoolManager.
    function _settle(address token, uint256 amount) private {
        POOL_MANAGER.sync(Currency.wrap(token));
        IERC20(token).safeTransfer(address(POOL_MANAGER), amount);
        // slither-disable-next-line unused-return
        POOL_MANAGER.settle();
    }

    function _priceLimit(bool zeroForOne) private pure returns (uint160) {
        return zeroForOne ? TickMath.MIN_SQRT_PRICE + 1 : TickMath.MAX_SQRT_PRICE - 1;
    }

    function _signed(uint256 amount) private pure returns (int256) {
        return SafeCast.toInt256(amount);
    }
}
// forge-lint: disable-end(calls-loop, unused-return)
