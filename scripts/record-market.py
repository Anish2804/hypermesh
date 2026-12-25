#!/usr/bin/env python3
"""Records real mainnet pool data for the searcher's tests: every Uniswap v2/v3 WETH/USDC pool before
and after a window of blocks, read with contracts/evm/script/PoolLens.sol, and all their logs in it.

Usage: scripts/record-market.py [archive RPC]. Read-only. Needs `forge build` in contracts/evm."""

import json
import sys
import time
import urllib.request
from pathlib import Path

RPC = sys.argv[1] if len(sys.argv) > 1 else "https://eth.drpc.org"
FIRST, BLOCKS = 26_564_000, 100
ROOT = Path(__file__).resolve().parent.parent
OUT = ROOT / "crates/hm-strategies/fixtures"
CODE = json.loads((ROOT / "crates/hm-evm-sim/fixtures/pool-code.json").read_text())
LENS = json.loads((ROOT / "contracts/evm/out/PoolLens.sol/PoolLens.json").read_text())


def rpc(method: str, params: list):
    body = json.dumps({"jsonrpc": "2.0", "id": 1, "method": method, "params": params}).encode()
    headers = {"content-type": "application/json", "user-agent": "hypermesh-build"}
    for attempt in range(5):
        try:
            request = urllib.request.Request(RPC, body, headers)
            with urllib.request.urlopen(request, timeout=25) as reply:
                answer = json.load(reply)
            if "result" in answer:
                return answer["result"]
            print(f"{method}: {answer.get('error')}", file=sys.stderr)
        except OSError as error:
            print(f"{method}: {error}", file=sys.stderr)
        time.sleep(1 + attempt)
    raise SystemExit("the RPC keeps failing; nothing was written")


def state(name: str, block: int) -> dict:
    pool = CODE[name]
    base = {"address": pool["address"]}
    if name == "v2":
        # getReserves()
        raw = rpc("eth_call", [{"to": pool["address"], "data": "0x0902f1ac"}, hex(block)])
        return base | {"reserve0": str(int(raw[2:66], 16)), "reserve1": str(int(raw[66:130], 16))}
    ticks = []
    while True:
        code = LENS["bytecode"]["object"] + pool["address"][2:].rjust(64, "0") + f"{len(ticks):064x}"
        raw = bytes.fromhex(rpc("eth_call", [{"data": code}, hex(block)])[2:])
        words = [int.from_bytes(raw[i : i + 32], "big", signed=True) for i in range(0, len(raw), 32)]
        for word, gross in zip(words[5::2], words[6::2]):
            net = word & (1 << 128) - 1
            ticks.append([word >> 128, str(net - (1 << 128) if net >> 127 else net), str(gross)])
        if words[4] < 700:  # A full page is 350 ticks of two words.
            break
    return base | {
        "fee": pool["fee"],
        "tickSpacing": pool["tickSpacing"],
        "sqrtPrice": str(words[0]),
        "tick": words[1],
        "liquidity": str(words[2]),
        "ticks": ticks,
    }


before = [state(name, FIRST - 1) for name in CODE]
after = [state(name, FIRST + BLOCKS - 1) for name in CODE]
window = {
    "address": [p["address"] for p in CODE.values()],
    "fromBlock": hex(FIRST),
    "toBlock": hex(FIRST + BLOCKS - 1),
}
logs = rpc("eth_getLogs", [window])
OUT.mkdir(parents=True, exist_ok=True)
market = {"firstBlock": FIRST, "lastBlock": FIRST + BLOCKS - 1, "before": before, "after": after}
(OUT / "market.json").write_text(json.dumps(market) + "\n")
lines = (json.dumps(log, separators=(",", ":")) for log in logs)
(OUT / "logs.jsonl").write_text("\n".join(lines) + "\n")
for b, a in zip(before, after):
    print(b["address"], len(b.get("ticks", [])), "ticks, changed:", b != a)
print(len(logs), "logs")
