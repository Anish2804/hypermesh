# Event log (`.hmev`)

One binary format for market data, written by `scripts/record-history.py` and `hm-paper`, read by the C++ backtester,
`hm-paper` and the Python reference. Little endian, no padding.

**Header, 32 bytes:** `HMEV0001`, record size `u32` = 48, `u32` 0, number of records `u64`, `u64` 0.

**Record, 48 bytes**
| Offset | Type | Field | Meaning |
|---|---|---|---|
| 0 | i64 | `ts` | Time in ns since 1970. Never decreases within a file |
| 8 | i64 | `source_ts` | Time given by the source, if `ts` is the time of receipt; else 0 |
| 16 | i64 | `price` | See kinds. USDC per ETH in 1e-8 |
| 24 | i64 | `qty` | See kinds. ETH in 1e-8 |
| 32 | u64 | `seq` | The source's own number: trade id, update id, or block << 16 \\| log index |
| 40 | u8 | `kind` | 1 to 5 |
| 41 | u8 | `side` | 0 buy or bid, 1 sell or ask |
| 42 | u16 | `source` | 1 Binance ETHUSDC, 2 Uniswap v3 USDC/WETH 0.05% |
| 44 | u32 | `flags` | Bit 0: last record of one update |

| Kind | Name | `price` | `qty` | `side` |
|---|---|---|---|---|
| 1 | trade | Price | Amount | Side of the taker |
| 2 | level | Price level of the order book | New amount at the level, 0 removes it | Bid or ask |
| 3 | book reset | 0 | 0 | 0. A full book follows |
| 4 | pool state | Pool price after a swap | ETH that moves the price by 0.01% | Side of the swapper |
| 5 | gas | Base fee of a block, in wei | 0 | 0 |

A reader refuses a file with another magic, record size, length or kind, or with decreasing `ts`.
