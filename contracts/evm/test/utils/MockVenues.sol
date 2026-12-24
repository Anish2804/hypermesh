// SPDX-License-Identifier: MIT
pragma solidity 0.8.39;

import {IERC20} from "@openzeppelin/contracts/token/ERC20/IERC20.sol";

/// @dev Test-only constant-product pair with the Uniswap v2 fee and checks.
contract MockV2Pair {
    address public immutable token0;
    address public immutable token1;

    constructor(address a, address b) {
        (token0, token1) = a < b ? (a, b) : (b, a);
    }

    uint256 private reserve0;
    uint256 private reserve1;

    function sync() public {
        reserve0 = IERC20(token0).balanceOf(address(this));
        reserve1 = IERC20(token1).balanceOf(address(this));
    }

    function getReserves() external view returns (uint112, uint112, uint32) {
        return (uint112(reserve0), uint112(reserve1), 0);
    }

    function swap(uint256 out0, uint256 out1, address to, bytes calldata) external {
        if (out0 > 0) IERC20(token0).transfer(to, out0);
        if (out1 > 0) IERC20(token1).transfer(to, out1);
        uint256 b0 = IERC20(token0).balanceOf(address(this));
        uint256 b1 = IERC20(token1).balanceOf(address(this));
        uint256 in0 = b0 > reserve0 - out0 ? b0 - (reserve0 - out0) : 0;
        uint256 in1 = b1 > reserve1 - out1 ? b1 - (reserve1 - out1) : 0;
        require(
            (b0 * 1000 - in0 * 3) * (b1 * 1000 - in1 * 3) >= reserve0 * reserve1 * 1_000_000, "K"
        );
        sync();
    }
}

/// @dev Test-only pool with a fixed price and the Uniswap v3 callback.
contract MockV3Pool {
    address public immutable token0;
    address public immutable token1;
    /// token1 per token0, in 1e18.
    uint256 public price;
    /// Asks for payment through a second, unexpected callback.
    bool public callsBackTwice;

    constructor(address a, address b, uint256 price_) {
        (token0, token1) = a < b ? (a, b) : (b, a);
        price = price_;
    }

    function setCallsBackTwice() external {
        callsBackTwice = true;
    }

    function swap(address to, bool zeroForOne, int256 amountIn, uint160, bytes calldata data)
        external
        returns (int256 delta0, int256 delta1)
    {
        uint256 amount = uint256(amountIn);
        uint256 out = zeroForOne ? amount * price / 1e18 : amount * 1e18 / price;
        (delta0, delta1) = zeroForOne ? (amountIn, -int256(out)) : (-int256(out), amountIn);
        IERC20(zeroForOne ? token1 : token0).transfer(to, out);
        IERC20 tokenIn = IERC20(zeroForOne ? token0 : token1);
        uint256 before = tokenIn.balanceOf(address(this));
        IV3Callback(msg.sender).uniswapV3SwapCallback(delta0, delta1, data);
        require(tokenIn.balanceOf(address(this)) == before + amount, "IIA");
        if (callsBackTwice) IV3Callback(msg.sender).uniswapV3SwapCallback(delta0, delta1, data);
    }
}

interface IV3Callback {
    function uniswapV3SwapCallback(int256, int256, bytes calldata) external;
}

/// @dev Test-only lender: takes at most `maxDebt` and pays `bonus` percent on top at 1:1.
contract MockAave {
    uint256 public maxDebt = type(uint256).max;
    uint256 public bonus = 5;

    function set(uint256 maxDebt_, uint256 bonus_) external {
        (maxDebt, bonus) = (maxDebt_, bonus_);
    }

    function liquidationCall(address collateral, address debt, address, uint256 amount, bool)
        external
    {
        if (amount > maxDebt) amount = maxDebt;
        IERC20(debt).transferFrom(msg.sender, address(this), amount);
        IERC20(collateral).transfer(msg.sender, amount * (100 + bonus) / 100);
    }
}
