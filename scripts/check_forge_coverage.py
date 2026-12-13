#!/usr/bin/env python3
"""Fail if `forge coverage --report summary` shows Total lines or branches below a threshold.

Usage: check_forge_coverage.py <summary.txt> <min_percent>
"""

from __future__ import annotations

import re
import sys


def main() -> int:
    path, minimum = sys.argv[1], float(sys.argv[2])
    total = next((ln for ln in open(path, encoding="utf-8") if ln.startswith("| Total")), None)
    if total is None:
        print("coverage: no Total row found", file=sys.stderr)
        return 1
    cells = [c.strip() for c in total.strip().strip("|").split("|")]
    # columns: File | % Lines | % Statements | % Branches | % Funcs
    pct = [float(m.group(1)) for c in cells[1:] if (m := re.match(r"([\d.]+)%", c))]
    lines, branches = pct[0], pct[2]
    print(f"coverage: lines {lines:.2f}%, branches {branches:.2f}% (min {minimum:.0f}%)")
    if lines < minimum or branches < minimum:
        print("coverage: below threshold", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
