"""Reference for docs/specs/backtester.md, to cross-check the C++ backtester.

Works the other way round: the C++ engine streams events, this goes from slot to slot and looks up
what was known at each moment. Only for logs without an order book.

Usage: python -m reference.backtest [NAME=VALUE]... LOG...   prints like `hm-backtest fills`"""

import struct
import sys
from bisect import bisect_left
from dataclasses import dataclass, field, fields
from pathlib import Path

SECOND = 10**9
SLOT, OFFSET = 12 * SECOND, 11 * SECOND
MAX_IMPACT = 20_000
UNIT, MILLION = 10**8, 10**6
TRADE, POOL, GAS = 1, 4, 5
RECORD = struct.Struct("<qqqqQBBHI")


@dataclass(frozen=True)
class Settings:
    entry: int = 0
    exit: int = 0
    size: int = 2 * UNIT
    block_delay: int = 4 * SECOND
    cex_latency: int = SECOND // 10
    cex_fee: int = 1_000
    pool_fee: int = 500
    slippage: int = 100
    tolerance: int = 500
    gas_units: int = 150_000
    priority_fee: int = 10**9
    max_position: int = 10 * UNIT
    max_loss: int = 1_000 * UNIT
    max_reverts: int = 20


class Series:
    """Values with the time from which they were known."""

    def __init__(self) -> None:
        self.times: list[int] = []
        self.values: list[tuple[int, int]] = []

    def before(self, time: int) -> tuple[int, int] | None:
        at = bisect_left(self.times, time)
        return self.values[at - 1] if at else None


@dataclass
class Data:
    start: int
    end: int
    series: dict[int, Series] = field(
        default_factory=lambda: {k: Series() for k in (TRADE, POOL, GAS)}
    )


def read(paths: list[Path]) -> Data:
    data: Data | None = None
    for path in paths:
        content = path.read_bytes()
        magic, size, _, count, _ = struct.unpack_from("<8sIIQQ", content)
        if magic != b"HMEV0001" or size != RECORD.size or len(content) != 32 + count * size:
            raise ValueError(f"{path} is not an event log")
        for time, _, price, qty, _, kind, _, _, _ in RECORD.iter_unpack(memoryview(content)[32:]):
            if data is None:
                data = Data(time, time)
            data.end = time + 1
            series = data.series[kind]
            series.times.append(time)
            series.values.append((price, qty))
    if data is None:
        raise ValueError("no events")
    return data


def div(a: int, b: int) -> int:
    """Division that rounds toward zero, like C++."""
    return a // b if (a < 0) == (b < 0) else -(-a // b)


def value(price: int, qty: int) -> int:
    return div(price * qty, UNIT)


def ppm(x: int, rate: int) -> int:
    return div(x * rate, MILLION)


Fill = tuple[int, int, int, int, int, int, int]


@dataclass
class Result:
    fills: list[Fill]
    samples: list[tuple[int, int, int]]
    trades: list[int]
    profit: int
    halt: int


def execute(pool: tuple[int, int], sign: int, qty: int, fee: int) -> int:
    price, depth = pool
    if depth <= 0 or (impact := qty * 50 // depth) > MAX_IMPACT:
        return 0
    moved = price - sign * ppm(price, impact)
    return moved - sign * ppm(moved, fee)


def run(data: Data, s: Settings) -> Result:  # noqa: PLR0912, PLR0915 (reads like the spec, in one piece)
    def known(kind: int, time: int) -> tuple[int, int] | None:
        return data.series[kind].before(time)

    fills: list[Fill] = []
    samples: list[tuple[int, int, int]] = []
    trades: list[int] = []
    cash = eth = position = reverts = halt = 0
    order: tuple[int, int, int, tuple[int, int]] | None = None

    first = -(-(data.start - OFFSET) // SLOT)
    number = first - 1
    while (slot := OFFSET + (number := number + 1) * SLOT) + s.block_delay < data.end:
        now, arrival = slot + s.block_delay, slot + s.block_delay + s.cex_latency
        looked = known(TRADE, now - s.cex_latency)
        pool, base, mark = known(POOL, now), known(GAS, now), known(TRADE, now)
        if looked is None or pool is None or base is None or mark is None:
            continue
        cex = looked[0]
        gas = s.gas_units * (base[0] + s.priority_fee) * cex // 10**18

        filled = None
        if order:
            sign, qty, limit, old = order
            order = None
            price = min(old[0], pool[0]) if sign > 0 else max(old[0], pool[0])
            got = execute((price, min(old[1], pool[1])), sign, qty, s.pool_fee)
            cash -= gas
            if got == 0 or sign * got < sign * limit:
                reverts += 1
                fills.append((now, 2, sign, got, qty, gas, cash))
            else:
                reverts = 0
                before = cash + gas
                cash += sign * value(got, qty)
                eth -= sign * qty
                position += sign * qty
                fills.append((now, 0, sign, got, qty, gas, cash))
                filled = (sign, qty, before)

        equity = cash + value(mark[0], eth)
        if number % 300 == 0:
            samples.append((now, equity, position))
        if halt == 0 and equity <= -s.max_loss:
            halt = 1
        if halt == 0 and reverts >= s.max_reverts:
            halt = 2

        if filled:
            if arrival < data.end:
                sign, qty, before = filled
                last = known(TRADE, arrival)
                assert last
                price = last[0] + sign * ppm(last[0], s.slippage)
                paid = value(price, qty)
                fee = ppm(paid, s.cex_fee)
                cash -= sign * paid + fee
                eth += sign * qty
                fills.append((arrival, 1, sign, div(paid * UNIT, qty), qty, fee, cash))
                trades.append(cash - before)
            continue
        if halt or slot + 2 * SLOT > data.end:
            continue
        for sign in (1, -1):
            closing = position * sign < 0
            qty = min(s.size, abs(position)) if closing else s.size
            if abs(position + sign * qty) > s.max_position:
                continue
            price = execute(pool, sign, qty, s.pool_fee)
            if price == 0:
                continue
            edge = div(sign * (price - cex) * MILLION, cex) - s.cex_fee - s.slippage
            edge -= gas * MILLION // value(cex, qty)
            if edge >= (s.exit if closing else s.entry):
                order = (sign, qty, price - sign * ppm(price, s.tolerance), pool)
                break

    final = known(TRADE, data.end)
    if position and final:
        price, base = final[0], known(GAS, data.end)
        assert base
        cost = ppm(value(price, abs(position)), s.cex_fee + s.pool_fee + s.slippage)
        cost += s.gas_units * (base[0] + s.priority_fee) * price // 10**18
        cash -= cost
        fills.append((data.end, 3, -1 if position > 0 else 1, price, abs(position), cost, cash))
        position = 0
    profit = cash + (value(final[0], eth) if final else 0)
    samples.append((data.end, profit, position))
    return Result(fills, samples, trades, profit, halt)


def main(args: list[str]) -> None:
    names = {f.name for f in fields(Settings)}
    pairs = [a.split("=") for a in args if "=" in a]
    if unknown := [n for n, _ in pairs if n not in names]:
        raise SystemExit(f"unknown settings {unknown}")
    settings = Settings(**{n: int(v) for n, v in pairs})
    result = run(read([Path(a) for a in args if "=" not in a]), settings)
    for fill in result.fills:
        print(*fill)
    counts = f"fills {len(result.fills)} samples {len(result.samples)} halt {result.halt}"
    print(f"profit {result.profit} {counts}")


if __name__ == "__main__":
    main(sys.argv[1:])
