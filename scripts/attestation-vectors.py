#!/usr/bin/env python3
"""Golden vectors for the order/fill encoding shared by the Solana and Sui escrows.

Independent of both implementations: bytes are packed here, hashed and signed with Foundry's
`cast`, using the public Anvil dev keys. Run it and compare with the constants in
contracts/sui/tests/attestation_tests.move and
contracts/solana/tests/tests/integration/shared_vectors.rs.
"""
import struct
import subprocess

# Public Anvil keys 0..2 (mnemonic "test test ... junk"); worthless by design.
KEYS = [
    "0xac0974bec39a17e36ba4a6b4d238ff944bacb478cbed5efcae784d7bf4f2ff80",
    "0x59c6995e998f97a5a0044966f0945389dc9e86dae88c7a8412f4603b6b78690d",
    "0x5de4111afa1a4b94908f83103eb1f1706367c2e68ca870fc3fb9a804cdab365a",
]


def cast(*args: str) -> str:
    return subprocess.run(["cast", *args], check=True, capture_output=True, text=True).stdout.strip()


def u64(value: int) -> bytes:
    return struct.pack("<Q", value)


DOMAIN, ESCROW = 2001, b"\xe5" * 32
order = (
    b"\xa1" * 32 + b"\xb2" * 32 + u64(1_000_000) + u64(1001) + b"\xc3" * 32 + u64(990_000)
    + b"\xd4" * 32 + b"\x00" * 32 + u64(7) + u64(1_700_000_600) + u64(1_700_003_600)
)
assert len(order) == 208
intent_id = cast("keccak", "0x" + (b"HyperMesh:Order:v1" + u64(DOMAIN) + ESCROW + order).hex())
message = (
    b"HyperMesh:Fill:v1" + u64(DOMAIN) + ESCROW + bytes.fromhex(intent_id[2:]) + u64(1001)
    + b"\xf6" * 32 + b"\xc3" * 32 + u64(995_000) + b"\xd4" * 32 + b"\x5a" * 32 + u64(1_700_001_000)
)
digest = cast("keccak", "0x" + message.hex())
print("intent_id", intent_id)
print("digest   ", digest)
signed = sorted(
    (cast("wallet", "address", key).lower(), cast("wallet", "sign", "--no-hash", "--private-key", key, digest))
    for key in KEYS
)
for address, signature in signed:
    print(address, signature)
