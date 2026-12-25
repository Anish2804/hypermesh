"""Compares the C++ backtester with the reference: every fill exactly, statistics to 1e-9.

Usage: python -m reference.crosscheck HM_BACKTEST LOG..."""

import math
import subprocess
import sys
from itertools import pairwise
from pathlib import Path
from statistics import fmean, pstdev, stdev

from reference.backtest import UNIT, Result, Settings, read, run

CAPITAL = 100_000 * UNIT
HOURS = 24 * 365
TOLERANCE = 1e-9
# Usual settings; many trades and closings; every trade loses until the loss limit; slow.
CASES: list[dict[str, int]] = [
    {"exit": -1_000},
    {"entry": -3_000, "exit": -3_000, "size": 5 * UNIT, "max_reverts": 10**6, "max_loss": 10**15},
    {"entry": -3_000, "exit": -3_000, "size": 3 * UNIT, "max_reverts": 10**6},
    {"entry": -2_500, "max_reverts": 10**6, "block_delay": 8 * 10**9, "cex_latency": 2 * 10**9},
]


def statistics(result: Result, max_position: int) -> list[float]:
    equity = [0, *(e for _, e, _ in result.samples)]
    returns = [(b - a) / CAPITAL for a, b in pairwise(equity)]
    mean, spread = fmean(returns), pstdev(returns)
    year = math.sqrt(HOURS)
    losses = math.sqrt(fmean(min(r, 0) ** 2 for r in returns))
    drawdown = max(max(equity[: i + 1]) - e for i, e in enumerate(equity)) / UNIT
    won = sum(t for t in result.trades if t > 0)
    lost = -sum(t for t in result.trades if t <= 0)
    traded = sum(price * qty // UNIT for _, kind, _, price, qty, _, _ in result.fills if kind < 2)  # noqa: PLR2004
    worst = sorted(returns)[: max(1, len(returns) // 100)]
    return [
        equity[-1] / UNIT,
        mean / stdev(returns) * year if spread else 0,
        mean / losses * year if losses else 0,
        mean * HOURS * CAPITAL / UNIT / drawdown if drawdown else 0,
        drawdown,
        sum(t > 0 for t in result.trades) / len(result.trades) if result.trades else 0,
        won / lost if lost else 0,
        traded / CAPITAL,
        fmean(abs(p) for _, _, p in result.samples) / max_position,
        max(0, -worst[-1]),
        max(0, -fmean(worst)),
        fmean((r - mean) ** 3 for r in returns) / spread**3 if spread else 0,
        fmean((r - mean) ** 4 for r in returns) / spread**4 if spread else 3,
    ]


def main(program: str, logs: list[str]) -> None:
    fills = 0
    data = read([Path(log) for log in logs])
    for case in CASES:
        settings = Settings(**case)
        result = run(data, settings)
        flags = [part for name, value in case.items() for part in ("--set", f"{name}={value}")]

        def ask(command: str, flags: list[str] = flags) -> list[str]:
            words = [program, command, *flags, *logs]
            done = subprocess.run(words, check=True, capture_output=True, text=True)  # noqa: S603
            return done.stdout.splitlines()

        *theirs, last = ask("fills")
        ours = [" ".join(map(str, fill)) for fill in result.fills]
        if (
            theirs != ours
            or f" profit {result.profit} " not in last
            or f"halt {result.halt}" not in last
        ):
            raise SystemExit(f"fills differ with {case}")
        for mine, other in zip(
            statistics(result, settings.max_position), map(float, ask("stats")), strict=True
        ):
            if not math.isclose(mine, other, rel_tol=TOLERANCE, abs_tol=1e-15):
                raise SystemExit(f"statistics differ with {case}: {mine} and {other}")
        fills += len(ours)
    print(f"{len(CASES)} settings, {fills} fills identical, statistics within {TOLERANCE}")


if __name__ == "__main__":
    main(sys.argv[1], sys.argv[2:])
