#!/usr/bin/env python3
"""Records Raydium's constant-product program and one real WSOL pool from Solana mainnet, for the
differential test in contracts/solana/tests. Read-only. The program id is from the official source,
raydium-io/raydium-cp-swap, programs/cp-swap/src/lib.rs (Apache-2.0).

Usage: scripts/record-raydium.py [Solana mainnet RPC]"""

import base64
import json
import sys
import time
import urllib.request
from pathlib import Path

RPC = sys.argv[1] if len(sys.argv) > 1 else "https://api.mainnet-beta.solana.com"
PROGRAM = "CPMMoo8L3F4NbTegBCKVNunggL7H1ZpdTHKxQB5qKP1C"
POOL = "Q2sPHPdUWFMg7M7wwrQKLrn619cAucfRsmhVJffodSp"  # WSOL/USELESS
OUT = Path(__file__).resolve().parent.parent / "contracts/solana/tests/fixtures/raydium"
ALPHABET = "123456789ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz"


def base58(data: bytes) -> str:
    n, out = int.from_bytes(data, "big"), ""
    while n:
        n, digit = divmod(n, 58)
        out = ALPHABET[digit] + out
    return "1" * (len(data) - len(data.lstrip(b"\0"))) + out


def fetch(addresses: list[str]) -> list[dict]:
    params = [addresses, {"encoding": "base64", "commitment": "finalized"}]
    body = json.dumps({"jsonrpc": "2.0", "id": 1, "method": "getMultipleAccounts", "params": params})
    headers = {"content-type": "application/json", "user-agent": "hypermesh-build"}
    for attempt in range(5):
        try:
            request = urllib.request.Request(RPC, body.encode(), headers)
            with urllib.request.urlopen(request, timeout=30) as reply:
                result = json.load(reply)["result"]
            print("slot", result["context"]["slot"])
            return result["value"]
        except (OSError, KeyError) as error:
            print(error, file=sys.stderr)
            time.sleep(2 + attempt)
    raise SystemExit("the RPC keeps failing; nothing was written")


def data(account: dict) -> bytes:
    return base64.b64decode(account["data"][0])


program, pool = fetch([PROGRAM, POOL])
assert pool["owner"] == PROGRAM and program["executable"]
raw = data(pool)
keys = [base58(raw[8 + 32 * i : 40 + 32 * i]) for i in range(10)]
names = {"config": keys[0], "vault0": keys[2], "vault1": keys[3], "mint0": keys[5], "mint1": keys[6]}
names |= {"observation": keys[9], "pool": POOL}
# The program account names the account that holds the code, behind a header of 45 bytes.
code_account = base58(data(program)[4:36])
*found, code = fetch([*names.values(), code_account])
OUT.mkdir(parents=True, exist_ok=True)
elf = data(code)[45:]
# The account is larger than the program. An ELF file ends with its section headers.
headers = int.from_bytes(elf[40:48], "little")
size, count = (int.from_bytes(elf[at : at + 2], "little") for at in (58, 60))
(OUT / "cp_swap.so").write_bytes(elf[: headers + size * count])
accounts = {
    name: {"address": address, "owner": a["owner"], "lamports": a["lamports"], "data": a["data"][0]}
    for (name, address), a in zip(names.items(), found)
}
(OUT / "accounts.json").write_text(json.dumps(accounts, indent=1) + "\n")
print({n: (a["address"], len(a["data"])) for n, a in accounts.items()}, (OUT / "cp_swap.so").stat().st_size)
