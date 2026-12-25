#!/usr/bin/env python3
"""Records the mainnet bytecode of one Uniswap v3 WETH/USDC pool per fee tier and of the v2 pair, for
the differential tests of hm-evm-sim. Addresses come from the official factories (sdk-core
addresses.ts, as in contracts/evm/test/fork). Usage: scripts/record-pool-code.py [archive RPC]"""

import json
import sys
import time
import urllib.request
from pathlib import Path

RPC = sys.argv[1] if len(sys.argv) > 1 else "https://eth.drpc.org"
BLOCK = hex(26_564_000)
V2_FACTORY = "0x5C69bEe701ef814a2B6a3EDD4B1652CB9cc5aA6f"
V3_FACTORY = "0x1F98431c8aD98523631AE4a59f267346ea31F984"
WETH = "c02aaa39b223fe8d0a0e5c4f27ead9083c756cc2"
USDC = "a0b86991c6218b36c1d19d4a2e9eb0ce3606eb48"
OUT = Path(__file__).resolve().parent.parent / "crates/hm-evm-sim/fixtures/pool-code.json"


def rpc(method: str, params: list) -> str:
    body = json.dumps({"jsonrpc": "2.0", "id": 1, "method": method, "params": params}).encode()
    headers = {"content-type": "application/json", "user-agent": "hypermesh-build"}
    for attempt in range(5):
        try:
            request = urllib.request.Request(RPC, body, headers)
            with urllib.request.urlopen(request, timeout=8) as reply:
                answer = json.load(reply)
            if "result" in answer:
                return answer["result"]
            print(f"{method}: {answer.get('error')}", file=sys.stderr)
        except OSError as error:
            print(f"{method}: {error}", file=sys.stderr)
        time.sleep(1 + attempt)
    raise SystemExit("the RPC keeps failing; nothing was written")


def call(to: str, data: str) -> str:
    return rpc("eth_call", [{"to": to, "data": data}, BLOCK])


def word(value: str | int) -> str:
    return f"{value:064x}" if isinstance(value, int) else value.rjust(64, "0")


pools = {}
# getPair(address,address) and getPool(address,address,uint24)
pair = "0x" + call(V2_FACTORY, "0xe6a43905" + word(USDC) + word(WETH))[-40:]
pools["v2"] = {"address": pair, "code": rpc("eth_getCode", [pair, BLOCK])}
for fee in (100, 500, 3000, 10000):
    pool = "0x" + call(V3_FACTORY, "0x1698ee82" + word(USDC) + word(WETH) + word(fee))[-40:]
    spacing = int(call(pool, "0xd0c93a7c"), 16)
    code = rpc("eth_getCode", [pool, BLOCK])
    pools[f"v3-{fee}"] = {"address": pool, "fee": fee, "tickSpacing": spacing, "code": code}
OUT.write_text(json.dumps(pools, indent=1) + "\n")
print({name: (p["address"], p.get("tickSpacing"), len(p["code"]) // 2 - 1) for name, p in pools.items()})
