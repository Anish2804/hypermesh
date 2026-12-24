// SPDX-License-Identifier: MIT
pragma solidity 0.8.39;

import {IHooks} from "v4-core/interfaces/IHooks.sol";
import {IPoolManager} from "v4-core/interfaces/IPoolManager.sol";
import {Hooks} from "v4-core/libraries/Hooks.sol";
import {LPFeeLibrary} from "v4-core/libraries/LPFeeLibrary.sol";
import {StateLibrary} from "v4-core/libraries/StateLibrary.sol";
import {BeforeSwapDelta, BeforeSwapDeltaLibrary} from "v4-core/types/BeforeSwapDelta.sol";
import {PoolId} from "v4-core/types/PoolId.sol";
import {PoolKey} from "v4-core/types/PoolKey.sol";

/// @title VolatilityFeeHook
/// @notice Uniswap v4 hook that raises the LP fee while the price moves, because that is when
///         liquidity providers lose most to arbitrage, and lowers it again when it is calm.
/// @dev fee = BASE_FEE + FEE_PER_TICK * (decayed past movement + movement in this block), capped.
///      The hook holds no funds, has no owner, and takes no fee itself. Nothing it does depends on
///      who is swapping. Threat notes: docs/security/volatility-fee-hook.md.
contract VolatilityFeeHook {
    using StateLibrary for IPoolManager;
    using LPFeeLibrary for uint24;

    struct Volatility {
        /// Price tick before the first swap of the latest block with a swap.
        int24 blockStartTick;
        /// Movement in ticks as of that block.
        uint32 movement;
        /// Timestamp of that block.
        uint48 updatedAt;
    }

    error NotPoolManager(address caller);
    error NotDynamicFee();

    /// @notice Fee without movement, in hundredths of a basis point: 0.05%.
    uint24 public constant BASE_FEE = 500;
    /// @notice Extra fee per tick of movement. One tick is about one basis point.
    uint24 public constant FEE_PER_TICK = 25;
    /// @notice Highest fee: 1%.
    uint24 public constant MAX_FEE = 10_000;
    /// @notice Movement fades linearly to zero over this many seconds without a swap.
    uint256 public constant DECAY_WINDOW = 10 minutes;

    /// @notice Uniswap v4 PoolManager.
    IPoolManager public immutable POOL_MANAGER;

    /// @notice State by pool.
    mapping(PoolId id => Volatility) public volatility;

    modifier onlyPoolManager() {
        if (msg.sender != address(POOL_MANAGER)) revert NotPoolManager(msg.sender);
        _;
    }

    /// @dev v4 reads a hook's permissions from its address, so a wrong address must not deploy.
    constructor(IPoolManager poolManager) {
        POOL_MANAGER = poolManager;
        // slither-disable-next-line uninitialized-local
        Hooks.Permissions memory permissions;
        permissions.beforeInitialize = true;
        permissions.beforeSwap = true;
        Hooks.validateHookPermissions(IHooks(address(this)), permissions);
    }

    /// @notice Rejects pools with a static fee, which would ignore the hook's fee.
    function beforeInitialize(address, PoolKey calldata key, uint160)
        external
        view
        onlyPoolManager
        returns (bytes4)
    {
        if (!key.fee.isDynamicFee()) revert NotDynamicFee();
        return IHooks.beforeInitialize.selector;
    }

    /// @notice Sets the fee of this swap.
    function beforeSwap(
        address,
        PoolKey calldata key,
        IPoolManager.SwapParams calldata,
        bytes calldata
    ) external onlyPoolManager returns (bytes4, BeforeSwapDelta, uint24) {
        PoolId id = key.toId();
        // slither-disable-next-line unused-return
        (, int24 tick,,) = POOL_MANAGER.getSlot0(id);
        Volatility memory state = volatility[id];
        if (state.updatedAt != block.timestamp) {
            state = _nextBlock(state, tick);
            volatility[id] = state;
        }
        uint24 fee = _fee(state.movement + _distance(tick, state.blockStartTick));
        return (
            IHooks.beforeSwap.selector,
            BeforeSwapDeltaLibrary.ZERO_DELTA,
            fee | LPFeeLibrary.OVERRIDE_FEE_FLAG
        );
    }

    /// @notice Fee the next swap would pay in the current block.
    function currentFee(PoolKey calldata key) external view returns (uint24) {
        PoolId id = key.toId();
        // slither-disable-next-line unused-return
        (, int24 tick,,) = POOL_MANAGER.getSlot0(id);
        Volatility memory state = volatility[id];
        if (state.updatedAt != block.timestamp) state = _nextBlock(state, tick);
        return _fee(state.movement + _distance(tick, state.blockStartTick));
    }

    function _nextBlock(Volatility memory state, int24 tick)
        private
        view
        returns (Volatility memory)
    {
        uint256 movement = 0;
        // The very first swap has no earlier tick to compare with.
        if (state.updatedAt != 0) {
            uint256 elapsed = block.timestamp - state.updatedAt;
            if (elapsed < DECAY_WINDOW) {
                // What happened in the last block counts from then, so it decays as well.
                movement = uint256(state.movement) + _distance(tick, state.blockStartTick);
                movement = movement * (DECAY_WINDOW - elapsed) / DECAY_WINDOW;
                // Enough for the highest fee; the cap also keeps the fee from staying there.
                uint256 cap = (MAX_FEE - BASE_FEE) / FEE_PER_TICK;
                if (movement > cap) movement = cap;
            }
        }
        // forge-lint: disable-next-line(unsafe-typecast)
        return Volatility(tick, uint32(movement), uint48(block.timestamp));
    }

    function _distance(int24 a, int24 b) private pure returns (uint32) {
        // Ticks are within ±887272, so the difference fits.
        // forge-lint: disable-next-line(unsafe-typecast)
        return uint32(uint24(a > b ? a - b : b - a));
    }

    function _fee(uint256 movement) private pure returns (uint24) {
        uint256 fee = BASE_FEE + FEE_PER_TICK * movement;
        // forge-lint: disable-next-line(unsafe-typecast)
        return fee > MAX_FEE ? MAX_FEE : uint24(fee);
    }
}
