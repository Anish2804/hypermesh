#!/usr/bin/env python3
"""Regenerate the README "By the numbers" table from docs/SCORECARD.md.

Rules enforced (brief §10.5 / §12.C):
  * only rows with Status == "measured" are published;
  * only Source "CI" or "bench" is publishable; "dev laptop" rows are never published;
  * latency/throughput/load areas (Engine, Backtester throughput, Pipeline, API, ML latency)
    are publishable only from "bench";
  * every published row must carry evidence and a date.

Usage: scripts/scorecard.py [--check]
  --check  validate only (non-zero exit on rule violations, README untouched). Used by CI.
"""

from __future__ import annotations

import argparse
import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
SCORECARD = ROOT / "docs" / "SCORECARD.md"
README = ROOT / "README.md"
TABLE_RE = re.compile(r"<!-- scorecard:table:start -->(.*?)<!-- scorecard:table:end -->", re.S)
README_RE = re.compile(r"(<!-- numbers:start -->)(.*?)(<!-- numbers:end -->)", re.S)
BENCH_ONLY_IDS = re.compile(r"^(LL-[1-4]|BT-1|DP-[1-3]|DP-6|DP-7|ML-4|API-[12]|XC-[12])$")
COLUMNS = ["ID", "Area", "Metric", "Target", "Measured", "Source", "Date", "Evidence", "Status"]


def parse_rows(text: str) -> list[dict[str, str]]:
    match = TABLE_RE.search(text)
    if not match:
        raise SystemExit("SCORECARD.md: table markers not found")
    rows = []
    for line in match.group(1).strip().splitlines():
        cells = [c.strip() for c in line.strip().strip("|").split("|")]
        if cells[0] in ("ID", "") or set(cells[0]) <= {"-"}:
            continue
        if len(cells) != len(COLUMNS):
            raise SystemExit(f"SCORECARD.md: malformed row: {line}")
        rows.append(dict(zip(COLUMNS, cells, strict=True)))
    return rows


def validate(rows: list[dict[str, str]]) -> tuple[list[dict[str, str]], list[str]]:
    errors: list[str] = []
    publishable = []
    for r in rows:
        if r["Status"] != "measured":
            continue
        rid = r["ID"]
        if r["Measured"] in ("", "–", "-"):
            errors.append(f"{rid}: status measured but no value")
        if r["Evidence"] in ("", "–", "-") or r["Date"] in ("", "–", "-"):
            errors.append(f"{rid}: measured rows need evidence and date")
        source = r["Source"]
        if source == "dev laptop":
            continue  # recorded for development, never published
        if source not in ("CI", "bench"):
            errors.append(f"{rid}: unknown source '{source}'")
            continue
        if BENCH_ONLY_IDS.match(rid) and source != "bench":
            errors.append(f"{rid}: performance metric must come from the benchmark machine")
            continue
        publishable.append(r)
    return publishable, errors


def render(rows: list[dict[str, str]]) -> str:
    if not rows:
        return (
            "\n_No published numbers yet. Every metric is \"not yet measured\"; "
            "see [docs/SCORECARD.md](docs/SCORECARD.md)._\n"
        )
    out = ["", "| Metric | Result | Conditions | Evidence |", "|---|---|---|---|"]
    for r in rows:
        out.append(
            f"| {r['Metric']} | {r['Measured']} | {r['Source']}, {r['Date']} | {r['Evidence']} |"
        )
    return "\n".join(out) + "\n"


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--check", action="store_true")
    args = parser.parse_args()

    publishable, errors = validate(parse_rows(SCORECARD.read_text(encoding="utf-8")))
    for e in errors:
        print(f"scorecard: {e}", file=sys.stderr)
    if errors:
        return 1
    if args.check:
        print(f"scorecard: OK ({len(publishable)} publishable rows)")
        return 0

    readme = README.read_text(encoding="utf-8")
    if not README_RE.search(readme):
        print("scorecard: README markers <!-- numbers:start/end --> not found", file=sys.stderr)
        return 1
    README.write_text(
        README_RE.sub(lambda m: m.group(1) + render(publishable) + m.group(3), readme),
        encoding="utf-8",
    )
    print(f"scorecard: README updated with {len(publishable)} rows")
    return 0


if __name__ == "__main__":
    sys.exit(main())
