// SPDX-License-Identifier: MIT
pragma solidity 0.8.39;

interface IV3PoolState {
    function slot0()
        external
        view
        returns (uint160 sqrtPrice, int24 tick, uint16, uint16, uint16, uint8, bool);
    function liquidity() external view returns (uint128);
    function tickSpacing() external view returns (int24);
    function tickBitmap(int16 word) external view returns (uint256);
    function ticks(int24 tick)
        external
        view
        returns (uint128 gross, int128 net, uint256, uint256, int56, uint160, uint32, bool);
}

/// @title PoolLens
/// @notice Returns the whole state of a Uniswap v3 pool from its constructor. Never deployed: an
///         `eth_call` without a recipient runs it and gets the result.
/// @dev Returns `abi.encode(uint160 sqrtPrice, int24 tick, uint128 liquidity, int256[] ticks)`,
///      with up to 350 ticks after the first `skip`, each as `index << 128 | uint128(net)` and its gross liquidity, in ascending order.
contract PoolLens {
    /// @dev What a constructor returns may not be longer than contract code: 24,576 bytes.
    uint256 internal constant PAGE = 350;

    constructor(IV3PoolState pool, uint256 skip) {
        (uint160 sqrtPrice, int24 tick,,,,,) = pool.slot0();
        int24 spacing = pool.tickSpacing();
        // The largest usable tick, rounded towards zero, and its bitmap word.
        int24 edge = 887_272 / spacing;
        int256[] memory found = new int256[](2 * PAGE);
        uint256 seen = 0;
        for (int24 word = -edge - 1 >> 8; word <= edge >> 8; ++word) {
            // Between the edges of int16 because the smallest spacing is 1.
            // forge-lint: disable-next-line(unsafe-typecast)
            uint256 bits = pool.tickBitmap(int16(word));
            for (uint256 bit = 0; bits != 0; ++bit) {
                if (bits & 1 == 1 && seen++ >= skip && seen <= skip + PAGE) {
                    // forge-lint: disable-next-line(unsafe-typecast)
                    int24 index = (word * 256 + int24(uint24(bit))) * spacing;
                    (uint128 gross, int128 net,,,,,,) = pool.ticks(index);
                    // forge-lint: disable-next-line(unsafe-typecast)
                    found[2 * (seen - skip) - 2] =
                        int256(index) << 128 | int256(uint256(uint128(net)));
                    found[2 * (seen - skip) - 1] = int256(uint256(gross));
                }
                bits >>= 1;
            }
        }
        uint256 count = seen < skip ? 0 : seen - skip;
        if (count > PAGE) count = PAGE;
        // forge-lint: disable-next-line(inline-assembly)
        assembly {
            mstore(found, mul(count, 2))
        }
        bytes memory result = abi.encode(sqrtPrice, tick, pool.liquidity(), found);
        assembly {
            return(add(result, 32), mload(result))
        }
    }
}
