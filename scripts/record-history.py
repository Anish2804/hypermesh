#!/usr/bin/env python3
"""Builds the backtester's market data: real Binance ETHUSDC trades and real swaps of the Uniswap v3
USDC/WETH 0.05% pool, as one event log per day (docs/specs/event-log.md). Read-only, no account needed.

Usage: record-history.py chain   reads swaps and base fees from mainnet into benchmarks/market/pool.csv.gz
       record-history.py build   downloads the trades, checks them against benchmarks/market/trades.sha256
                                 (written on the first run) and writes .local/market/DAY.hmev

Binance's files are not redistributed: everyone downloads them from data.binance.vision."""

import csv
import gzip
import hashlib
import io
import json
import struct
import sys
import time
import urllib.error
import urllib.request
import zipfile
from concurrent.futures import ThreadPoolExecutor
from datetime import UTC, date, datetime, timedelta
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
DATA = ROOT / "benchmarks/market"
OUT = ROOT / ".local/market"
FIRST, DAYS = date(2026, 11, 30), 21
# The first serves wide log ranges, the second fee history. Both drop a request now and then.
LOGS, OTHER = "https://rpc.mevblocker.io", "https://eth.drpc.org"
POOL = "0x88e6A0c2dDD26FEEb64F039a2c41296FcB3f5640"
SWAP = "0xc42079f94a6350d7e6235f29174924f928cc2ac818eb64fed8004e115fbcca67"
TRADES = "https://data.binance.vision/data/spot/daily/aggTrades/ETHUSDC/ETHUSDC-aggTrades-{}.zip"
STEP = 1_000  # blocks per request

RECORD = struct.Struct("<qqqqQBBHI")
TRADE, POOL_STATE, GAS = 1, 4, 5
BINANCE, UNISWAP = 1, 2
LAST = 1


def get(url: str, body: bytes | None = None) -> bytes:
    headers = {"content-type": "application/json", "user-agent": "hypermesh-build"}
    with urllib.request.urlopen(urllib.request.Request(url, body, headers), timeout=20) as reply:
        return reply.read()


def rpc(method: str, params: list, url: str = OTHER):
    body = json.dumps({"jsonrpc": "2.0", "id": 1, "method": method, "params": params}).encode()
    for attempt in range(12):
        try:
            return json.loads(get(url, body))["result"]
        except (OSError, KeyError, ValueError):
            time.sleep(min(0.5 * 2**attempt, 8))
    raise SystemExit(f"{method} keeps failing; nothing was written")


def block_at(second: int) -> int:
    """First block at or after a time."""
    low, high = 1, int(rpc("eth_blockNumber", []), 16)
    while low < high:
        middle = (low + high) // 2
        if int(rpc("eth_getBlockByNumber", [hex(middle), False])["timestamp"], 16) < second:
            low = middle + 1
        else:
            high = middle
    return low


def chain() -> None:
    start = int(datetime(FIRST.year, FIRST.month, FIRST.day, tzinfo=UTC).timestamp())
    first, end = block_at(start), block_at(start + DAYS * 86_400)
    print(f"blocks {first} to {end - 1}")

    parts = OUT / "parts"
    parts.mkdir(parents=True, exist_ok=True)

    def part(at: int) -> list[list[int]]:
        saved = parts / f"{at}.json"
        if saved.exists():
            return json.loads(saved.read_text())
        to = min(at + STEP, end) - 1
        query = {"address": POOL, "topics": [SWAP], "fromBlock": hex(at), "toBlock": hex(to)}
        logs = rpc("eth_getLogs", [query], LOGS)
        fees = rpc("eth_feeHistory", [hex(to - at + 1), hex(to), []])
        assert int(fees["oldestBlock"], 16) == at
        rows = []
        for log in logs:
            words = [int(log["data"][2 + 64 * i : 66 + 64 * i], 16) for i in range(5)]
            block = int(log["blockNumber"], 16)
            bought = int(words[1] >= 1 << 255)  # WETH left the pool, so somebody bought ETH
            fee = int(fees["baseFeePerGas"][block - at], 16)
            index = int(log["logIndex"], 16)
            rows.append([block, index, int(log["blockTimestamp"], 16), bought, words[2], words[3], fee])
        saved.write_text(json.dumps(sorted(rows)))
        print(".", end="", flush=True)
        return sorted(rows)

    with ThreadPoolExecutor(4) as threads:
        rows = [row for rows in threads.map(part, range(first, end, STEP)) for row in rows]
    text = io.StringIO()
    writer = csv.writer(text, lineterminator="\n")
    writer.writerow(["block", "log", "time", "bought_eth", "sqrt_price_x96", "liquidity", "base_fee"])
    writer.writerows(rows)
    DATA.mkdir(parents=True, exist_ok=True)
    (DATA / "pool.csv.gz").write_bytes(gzip.compress(text.getvalue().encode(), 9, mtime=0))
    print(len(rows), "swaps in", (DATA / "pool.csv.gz").stat().st_size, "bytes")


def decimal(text: str) -> int:
    """A decimal number in units of 1e-8, exactly."""
    whole, _, rest = text.partition(".")
    assert len(rest) <= 8
    return int(whole) * 10**8 + int(rest.ljust(8, "0"))


def trades(day: str, pinned: dict[str, str]) -> list[bytes]:
    url = TRADES.format(day)
    cached = OUT / "raw" / url.rsplit("/", 1)[1]
    if not cached.exists():
        cached.parent.mkdir(parents=True, exist_ok=True)
        for attempt in range(5):
            try:
                content = get(url)
                break
            except OSError:
                time.sleep(2**attempt)
        else:
            raise SystemExit(f"can't download {url}")
        cached.write_bytes(content)
    content = cached.read_bytes()
    digest = hashlib.sha256(content).hexdigest()
    if day not in pinned:
        pinned[day] = get(url + ".CHECKSUM").split()[0].decode()
    if digest != pinned[day]:
        raise SystemExit(f"{cached} has another checksum than expected")
    records = []
    with zipfile.ZipFile(io.BytesIO(content)) as archive:
        lines = io.TextIOWrapper(archive.open(archive.namelist()[0]))
        for row in csv.reader(lines):
            if not row[0].isdigit():
                continue
            # id, price, quantity, first id, last id, time in microseconds, buyer is maker, ...
            nanos = int(row[5]) * 1_000
            side = 1 if row[6].lower() == "true" else 0
            price, amount = decimal(row[1]), decimal(row[2])
            records.append((nanos, RECORD.pack(nanos, 0, price, amount, int(row[0]), TRADE, side, BINANCE, LAST)))
    return records


def pool_day(rows: list[list[int]]) -> list:
    records = []
    for i, (block, log, second, bought, root, liquidity, fee) in enumerate(rows):
        nanos = second * 10**9
        last = LAST if i + 1 == len(rows) or rows[i + 1][0] != block else 0
        if i == 0 or rows[i - 1][0] != block:
            records.append((nanos, RECORD.pack(nanos, 0, fee, 0, block, GAS, 0, UNISWAP, LAST)))
        # The pool counts wei per millionth of a dollar. Price: 1e-8 USDC per ETH.
        price = (10**20 << 192) // root**2
        # ETH (1e-8) that moves the price by 0.01%, at this liquidity.
        depth = liquidity * root * 5 // ((10**15) << 96)
        side = 0 if bought else 1
        records.append((nanos, RECORD.pack(nanos, 0, price, depth, block << 16 | log, POOL_STATE, side, UNISWAP, last)))
    return records


def build() -> None:
    path = DATA / "trades.sha256"
    pinned = {d: h for h, d in (line.split() for line in path.read_text().splitlines())} if path.exists() else {}
    swaps: dict[str, list[list[int]]] = {}
    with gzip.open(DATA / "pool.csv.gz", "rt") as file:
        next(file)
        for line in file:
            row = [int(x) for x in line.split(",")]
            swaps.setdefault(datetime.fromtimestamp(row[2], UTC).date().isoformat(), []).append(row)
    OUT.mkdir(parents=True, exist_ok=True)
    total = 0
    for offset in range(DAYS):
        day = (FIRST + timedelta(offset)).isoformat()
        # Stable: at equal times the chain comes first, then the order of the source.
        records = sorted(pool_day(swaps[day]) + trades(day, pinned), key=lambda r: r[0])
        body = b"".join(r for _, r in records)
        header = struct.pack("<8sIIQQ", b"HMEV0001", RECORD.size, 0, len(records), 0)
        (OUT / f"{day}.hmev").write_bytes(header + body)
        total += len(records)
        print(day, len(records), hashlib.sha256(header + body).hexdigest()[:16], flush=True)
    path.write_text("".join(f"{pinned[d]}  {d}\n" for d in sorted(pinned)))
    print(total, "events")


if __name__ == "__main__":
    {"chain": chain, "build": build}[sys.argv[1]]()
