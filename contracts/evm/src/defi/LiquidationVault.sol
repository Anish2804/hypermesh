// SPDX-License-Identifier: MIT
pragma solidity 0.8.39;

import {IAavePool, IWETH} from "../interfaces/IVenues.sol";
import {FlashExecutor} from "./FlashExecutor.sol";
import {IERC20} from "@openzeppelin/contracts/token/ERC20/IERC20.sol";
import {SafeERC20} from "@openzeppelin/contracts/token/ERC20/utils/SafeERC20.sol";
import {IPoolManager} from "v4-core/interfaces/IPoolManager.sol";

/// @title LiquidationVault
/// @notice Liquidates Aave v3 positions with borrowed funds: profit or revert.
contract LiquidationVault is FlashExecutor {
    using SafeERC20 for IERC20;

    /// @notice Aave v3 pool.
    IAavePool public immutable AAVE;

    constructor(address owner_, IPoolManager poolManager, IWETH weth, IAavePool aave)
        FlashExecutor(owner_, poolManager, weth)
    {
        AAVE = aave;
    }

    /// @notice Repays up to `debtToCover` for `borrower`, sells the seized collateral along `hops`
    ///         for `debtAsset`, and keeps the difference. Aave rejects healthy positions.
    /// @param hops Empty if collateral and debt are the same asset.
    /// @param minProfit Least acceptable profit in `debtAsset`. Zero still requires a profit.
    function liquidate(
        address collateralAsset,
        address debtAsset,
        address borrower,
        uint256 debtToCover,
        Hop[] calldata hops,
        uint256 minProfit,
        uint256 deadline
    ) external onlyOwner returns (uint256 profit) {
        bytes memory data = abi.encode(collateralAsset, borrower, hops);
        return _execute(debtAsset, debtToCover, minProfit, deadline, data);
    }

    function _useFunds(address debtAsset, uint256 amount, bytes memory data) internal override {
        (address collateralAsset, address borrower, Hop[] memory hops) =
            abi.decode(data, (address, address, Hop[]));
        IERC20 collateral = IERC20(collateralAsset);
        uint256 balanceBefore = collateral.balanceOf(address(this));
        IERC20(debtAsset).forceApprove(address(AAVE), amount);
        AAVE.liquidationCall(collateralAsset, debtAsset, borrower, amount, false);
        // Aave may take less than offered.
        IERC20(debtAsset).forceApprove(address(AAVE), 0);
        if (collateralAsset == debtAsset) return;
        uint256 seized = collateral.balanceOf(address(this)) - balanceBefore;
        _swap(collateralAsset, seized, hops, debtAsset);
    }
}
