// SPDX-License-Identifier: MIT
pragma solidity 0.8.39;

/// @dev Only the functions HyperMesh calls, copied from the upstream interfaces.

/// @notice Uniswap/v2-core, IUniswapV2Pair.
interface IUniswapV2Pair {
    function getReserves() external view returns (uint112, uint112, uint32);
    function swap(uint256 amount0Out, uint256 amount1Out, address to, bytes calldata data) external;
}

/// @notice Uniswap/v3-core, IUniswapV3PoolActions.
interface IUniswapV3Pool {
    function swap(
        address recipient,
        bool zeroForOne,
        int256 amountSpecified,
        uint160 sqrtPriceLimitX96,
        bytes calldata data
    ) external returns (int256 amount0, int256 amount1);
}

/// @notice aave-dao/aave-v3-origin, IPool.
interface IAavePool {
    function liquidationCall(
        address collateralAsset,
        address debtAsset,
        address borrower,
        uint256 debtToCover,
        bool receiveAToken
    ) external;

    function getUserAccountData(address user)
        external
        view
        returns (
            uint256 totalCollateralBase,
            uint256 totalDebtBase,
            uint256 availableBorrowsBase,
            uint256 currentLiquidationThreshold,
            uint256 ltv,
            uint256 healthFactor
        );
}

/// @notice Canonical WETH9.
interface IWETH {
    function deposit() external payable;
    function withdraw(uint256 amount) external;
}
