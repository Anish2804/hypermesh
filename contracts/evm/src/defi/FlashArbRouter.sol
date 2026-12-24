// SPDX-License-Identifier: MIT
pragma solidity 0.8.39;

import {IWETH} from "../interfaces/IVenues.sol";
import {FlashExecutor} from "./FlashExecutor.sol";
import {IPoolManager} from "v4-core/interfaces/IPoolManager.sol";

/// @title FlashArbRouter
/// @notice Atomic arbitrage across Uniswap v2, v3 and v4 with borrowed funds: profit or revert.
/// @dev For price differences between pools only. The searcher that calls it never targets a
///      user's pending transaction (ADR-0002).
contract FlashArbRouter is FlashExecutor {
    constructor(address owner_, IPoolManager poolManager, IWETH weth)
        FlashExecutor(owner_, poolManager, weth)
    {}

    /// @notice Borrows `amount` of `token`, swaps it along `hops` back into `token`, and keeps the
    ///         difference.
    /// @param minProfit Least acceptable profit in `token`. Zero still requires a profit.
    function arbitrage(
        address token,
        uint256 amount,
        Hop[] calldata hops,
        uint256 minProfit,
        uint256 deadline
    ) external onlyOwner returns (uint256 profit) {
        return _execute(token, amount, minProfit, deadline, abi.encode(hops));
    }

    function _useFunds(address token, uint256 amount, bytes memory data) internal override {
        _swap(token, amount, abi.decode(data, (Hop[])), token);
    }
}
