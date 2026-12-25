#!/usr/bin/env python3
"""Records the mainnet state that a searcher run needs, as a genesis file for a local Anvil
(scripts/searcher.sh). Read-only.

Usage: scripts/record-searcher.py [archive RPC] [-v]
Needs `forge build` in contracts/evm and `cargo build -p hm-searcher`. It runs the searcher once
against an Anvil fork whose requests go through a recording proxy. The slots of the v3 pools' ticks
are fetched in bulk before that, because one request per slot would take an hour."""

import http.server
import json
import subprocess
import sys
import threading
import time
import urllib.request
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

BLOCK = 26_564_083
PORT = 18546
UPSTREAM = next((a for a in sys.argv[1:] if a != "-v"), "https://eth.drpc.org")
ROOT = Path(__file__).resolve().parent.parent
OUT = ROOT / "crates/hm-searcher/fixtures/genesis-26564083.json"
POOLS = json.loads((ROOT / "crates/hm-evm-sim/fixtures/pool-code.json").read_text())
LENS = json.loads((ROOT / "contracts/evm/out/PoolLens.sol/PoolLens.json").read_text())
# Returns the storage slots named in the call data. Runs in place of a pool in an `eth_call`.
DUMPER = "0x5f5b36811460135780355481526020016001565b365ff3"
# Contracts of the protocol itself (EIP-2935 and EIP-4788). Every block writes to them and no trade
# reads them, so the recording leaves them out.
SYSTEM = (
    "0x0000f90827f1c53a10cb7a02335b175320002935",
    "0x000f3df6d732807ef1319fb7b8bb8522d0beac02",
)
MASK = (1 << 64) - 1
VERBOSE = "-v" in sys.argv

accounts: dict[str, dict] = {}
lock = threading.Lock()


def keccak256(data: bytes) -> bytes:
    """Keccak-256 as in Ethereum, for inputs shorter than one block of 136 bytes."""
    block = bytearray(data.ljust(136, b"\0"))
    block[len(data)] ^= 1
    block[135] ^= 0x80
    a = [int.from_bytes(block[i : i + 8], "little") for i in range(0, 136, 8)] + [0] * 8
    r = 1
    for _ in range(24):
        c = [a[x] ^ a[x + 5] ^ a[x + 10] ^ a[x + 15] ^ a[x + 20] for x in range(5)]
        for x in range(5):
            n = c[(x + 1) % 5]
            d = c[x - 1] ^ ((n << 1 | n >> 63) & MASK)
            for y in range(0, 25, 5):
                a[x + y] ^= d
        x, y, lane = 1, 0, a[1]
        for t in range(24):
            x, y = y, (2 * x + 3 * y) % 5
            n = (t + 1) * (t + 2) // 2 % 64
            a[x + 5 * y], lane = (lane << n | lane >> (64 - n)) & MASK, a[x + 5 * y]
        for y in range(0, 25, 5):
            row = a[y : y + 5]
            for x in range(5):
                a[x + y] = row[x] ^ (~row[(x + 1) % 5] & MASK & row[(x + 2) % 5])
        for j in range(7):
            r = (r << 1 ^ (r >> 7) * 0x71) & 0xFF
            if r & 2:
                a[0] ^= 1 << ((1 << j) - 1)
    return b"".join(lane.to_bytes(8, "little") for lane in a[:4])


class Refused(Exception):
    """The upstream node answered with an error."""


def upstream(body: bytes) -> bytes:
    headers = {"content-type": "application/json", "user-agent": "hypermesh-build"}
    # Free nodes drop a request now and then. Asking again is faster than waiting.
    error: object = None
    for attempt in range(8):
        try:
            request = urllib.request.Request(UPSTREAM, body, headers)
            with urllib.request.urlopen(request, timeout=15 if b"eth_call" in body else 3) as reply:
                answer = reply.read()
            reply = json.loads(answer)
            if "result" in reply:
                return answer
            error = reply.get("error")
        except OSError as failed:
            error = failed
        time.sleep(0.2 * attempt)
    raise Refused(error)


def rpc(method: str, params: list):
    start = time.time()
    body = json.dumps({"jsonrpc": "2.0", "id": 1, "method": method, "params": params}).encode()
    result = json.loads(upstream(body))["result"]
    if VERBOSE:
        print(f"{time.time() - start:6.2f} s  {method} {str(params)[:130]}", file=sys.stderr, flush=True)
    return result


def words(answer: str) -> list[int]:
    raw = bytes.fromhex(answer[2:])
    return [int.from_bytes(raw[i : i + 32], "big") for i in range(0, len(raw), 32)]


def prefetch(pool: dict) -> int:
    """Stores what a load of this v3 pool reads: globals, ticks (slot 5) and tick bitmap (slot 6)."""
    address, spacing, ticks = pool["address"], pool["tickSpacing"], []
    while True:
        code = LENS["bytecode"]["object"] + address[2:].rjust(64, "0") + f"{len(ticks):064x}"
        page = words(rpc("eth_call", [{"data": code}, hex(BLOCK)]))
        ticks += [(w >> 128) - (1 << 128 if w >> 255 else 0) for w in page[5::2]]
        if page[4] < 700:
            break
    edge = 887_272 // spacing
    slots = list(range(8))

    def mapping(key: int, base: int) -> int:
        data = key.to_bytes(32, "big", signed=True) + base.to_bytes(32, "big")
        return int.from_bytes(keccak256(data), "big")

    for tick in ticks:
        slots += [mapping(tick, 5) + i for i in range(4)]
    # Every swap in a new block writes the next price observation (from slot 8 on).
    globals_ = int(rpc("eth_getStorageAt", [address, "0x0", hex(BLOCK)]), 16)
    index, cardinality = globals_ >> 184 & 0xFFFF, globals_ >> 200 & 0xFFFF
    slots += [8 + (index + i) % cardinality for i in range(400)]
    slots += [mapping(word, 6) for word in range((-edge - 1) >> 8, (edge >> 8) + 1)]

    def dump(part: list[int]) -> list[int]:
        call = {"to": address, "data": "0x" + "".join(f"{s:064x}" for s in part)}
        return words(rpc("eth_call", [call, hex(BLOCK), {address: {"code": DUMPER}}]))

    parts = [slots[i : i + 1000] for i in range(0, len(slots), 1000)]
    values = [value for part in parts for value in dump(part)]
    assert len(values) == len(slots)
    with lock:
        store = accounts.setdefault(address, {"storage": {}})["storage"]
        store |= {f"0x{s:064x}": f"0x{v:064x}" for s, v in zip(slots, values)}
    return len(slots)


FIELDS = {"eth_getBalance": "balance", "eth_getCode": "code", "eth_getTransactionCount": "nonce"}


def answer(call: dict) -> object:
    """From the recording if possible, otherwise from upstream into the recording."""
    method, params = call["method"], call.get("params", [])
    if method in ("eth_getAccountInfo", "anvil_nodeInfo"):
        raise Refused("not supported")  # Anvil tries them first and then does without.
    if method != "eth_getStorageAt" and method not in FIELDS:
        return rpc(method, params)
    if params[0].lower() in SYSTEM:
        return "0x" if method == "eth_getCode" else "0x0"
    with lock:
        account = accounts.setdefault(params[0].lower(), {"storage": {}})
    if method == "eth_getStorageAt":
        slot = f"0x{int(params[1], 16):064x}"
        if slot not in account["storage"]:
            account["storage"][slot] = f"0x{int(rpc(method, params), 16):064x}"
        return account["storage"][slot]
    field = FIELDS[method]
    if field not in account:
        account[field] = rpc(method, params)
    return account[field]


class Proxy(http.server.BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"
    # One packet per reply. Otherwise each of the many small requests waits 40 ms for an ACK.
    wbufsize = -1
    disable_nagle_algorithm = True

    def log_message(self, *_: object) -> None: ...

    @staticmethod
    def reply(call: dict) -> dict:
        reply = {"jsonrpc": "2.0", "id": call["id"]}
        try:
            return reply | {"result": answer(call)}
        except Refused as error:
            return reply | {"error": {"code": -32601, "message": str(error)}}

    def do_POST(self) -> None:
        calls = json.loads(self.rfile.read(int(self.headers["content-length"])))
        single = not isinstance(calls, list)
        replies = [self.reply(call) for call in ([calls] if single else calls)]
        body = json.dumps(replies[0] if single else replies).encode()
        self.send_response(200)
        self.send_header("content-type", "application/json")
        self.send_header("content-length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)


def main() -> None:
    known = "0xc5d2460186f7233c927e7db2dcc703c0e500b653ca82273b7bfad8045d85a470"
    assert "0x" + keccak256(b"").hex() == known
    start = time.time()
    with ThreadPoolExecutor(4) as workers:
        counts = list(workers.map(prefetch, (p for name, p in POOLS.items() if name != "v2")))
    print(f"{sum(counts)} slots of the v3 pools in {time.time() - start:.0f} s", flush=True)
    header = rpc("eth_getBlockByNumber", [hex(BLOCK), False])

    server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), Proxy)
    threading.Thread(target=server.serve_forever, daemon=True).start()
    fork = f"http://127.0.0.1:{server.server_port}"
    command = ["anvil", "--port", str(PORT), "--silent", "--fork-url", fork]
    command += ["--fork-block-number", str(BLOCK), "--chain-id", "31337", "--no-storage-caching"]
    anvil = subprocess.Popen(command)
    try:
        for _ in range(120):
            if not subprocess.run(["cast", "bn", "--rpc-url", f"http://127.0.0.1:{PORT}"], capture_output=True).returncode:
                break
            time.sleep(0.5)
        run = [ROOT / "target/debug/hm-searcher-fork", "--ws", f"ws://127.0.0.1:{PORT}"]
        subprocess.run(run, cwd=ROOT, check=True, timeout=240)
    finally:
        anvil.kill()
    alloc = {}
    for address, account in sorted(accounts.items()):
        storage = {s: v for s, v in sorted(account["storage"].items()) if int(v, 16)}
        if account.get("code", "0x") == "0x" and not storage:
            continue  # Made up by the run.
        nonce = account.get("nonce", "0x0")
        fields = {"balance": account.get("balance", "0x0"), "nonce": nonce, "code": account.get("code", "0x")}
        alloc[address] = fields | {"storage": storage}
    genesis = {
        "config": {"chainId": 31337},
        "number": hex(BLOCK),
        "timestamp": header["timestamp"],
        "baseFeePerGas": header["baseFeePerGas"],
        "gasLimit": header["gasLimit"],
        "difficulty": "0x0",
        "alloc": alloc,
    }
    OUT.parent.mkdir(parents=True, exist_ok=True)
    OUT.write_text(json.dumps(genesis, separators=(",", ":")) + "\n")
    slots = sum(len(a["storage"]) for a in alloc.values())
    print(f"{OUT.name}: {len(alloc)} accounts, {slots} slots, {OUT.stat().st_size >> 10} KiB")


main()
