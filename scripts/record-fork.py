#!/usr/bin/env python3
"""Records the mainnet state that the fork tests read, so that CI can run them offline.

Usage: scripts/record-fork.py [upstream RPC with archive state]
Runs `forge test` (profile `fork`) through a local proxy and writes every account and storage slot
it asked for to contracts/evm/test/fixtures/mainnet-26564000.json.
"""

import http.server
import json
import os
import subprocess
import sys
import threading
import time
import urllib.error
import urllib.request
from pathlib import Path

BLOCK = 26_564_000
UPSTREAM = sys.argv[1] if len(sys.argv) > 1 else "https://eth.drpc.org"
ROOT = Path(__file__).resolve().parent.parent
OUT = ROOT / f"contracts/evm/test/fixtures/mainnet-{BLOCK}.json"

accounts: dict[str, dict] = {}
block: dict = {}
lock = threading.Lock()


def upstream(body: bytes) -> tuple[int, bytes]:
    headers = {"content-type": "application/json", "user-agent": "hypermesh-build"}
    for attempt in range(8):
        try:
            request = urllib.request.Request(UPSTREAM, body, headers)
            with urllib.request.urlopen(request, timeout=20) as reply:
                return 200, reply.read()
        except urllib.error.HTTPError as error:
            if error.code != 429:
                return error.code, error.read()
        except OSError:
            pass
        time.sleep(1 + attempt)
    raise SystemExit("the upstream RPC keeps failing")


def record(call: dict, result: object) -> None:
    method, params = call["method"], call.get("params", [])
    if method == "eth_getBlockByNumber" and isinstance(result, dict):
        block.update(result)
    fields = {"eth_getBalance": "balance", "eth_getCode": "code", "eth_getTransactionCount": "nonce"}
    if not isinstance(result, str) or not (method in fields or method == "eth_getStorageAt"):
        return
    account = accounts.setdefault(params[0].lower(), {"storage": {}})
    if method == "eth_getStorageAt":
        slot = f"0x{int(params[1], 16):064x}"
        account["storage"][slot] = f"0x{int(result, 16):064x}"
    else:
        account[fields[method]] = result


class Proxy(http.server.BaseHTTPRequestHandler):
    def log_message(self, *_: object) -> None: ...

    def do_POST(self) -> None:
        body = self.rfile.read(int(self.headers["content-length"]))
        status, reply = upstream(body)
        if status == 200:
            calls, results = json.loads(body), json.loads(reply)
            if not isinstance(calls, list):
                calls, results = [calls], [results]
            by_id = {r["id"]: r.get("result") for r in results}
            with lock:
                for call in calls:
                    record(call, by_id.get(call["id"]))
        self.send_response(status)
        self.send_header("content-type", "application/json")
        self.send_header("content-length", str(len(reply)))
        self.end_headers()
        self.wfile.write(reply)


server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Proxy)
threading.Thread(target=server.serve_forever, daemon=True).start()
env = os.environ | {"FOUNDRY_PROFILE": "fork", "ETH_RPC_URL": f"http://127.0.0.1:{server.server_port}"}
test = ["forge", "test", "--threads", "1", "--no-storage-caching"]
code = subprocess.run(test, cwd=ROOT / "contracts/evm", env=env, check=False).returncode
if code != 0:
    raise SystemExit("the tests failed; nothing was written")
if int(block["number"], 16) != BLOCK:
    raise SystemExit("recorded another block")
# Without code it is an account the tests made up.
used = {a: v for a, v in accounts.items() if v.get("code", "0x") != "0x"}
OUT.write_text(json.dumps(used, indent=1, sort_keys=True) + "\n")
slots = sum(len(a["storage"]) for a in used.values())
print(f"{OUT.name}: {len(used)} accounts, {slots} slots, timestamp {int(block['timestamp'], 16)}")
