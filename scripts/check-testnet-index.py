#!/usr/bin/env python3
"""Compares the indexed testnet intents with the recorded run. Exit code 1 while they differ."""

import json
import os
import subprocess
import sys

DOMAINS = {1002: "solana-1002", 2002: "sui-2002"}
QUERY = """
SELECT coalesce(json_agg(r), '[]') FROM (
  SELECT '0x' || encode(i.intent_id, 'hex') AS intent, i.last_event, i.fill_chain,
         i.fill ->> 'destinationTxRef' AS fill,
         (SELECT '0x' || encode(tx, 'hex') FROM chain_events e
           WHERE e.intent_id = i.intent_id AND kind = 'IntentOpened') AS open_tx,
         (SELECT '0x' || encode(tx, 'hex') FROM chain_events e
           WHERE e.intent_id = i.intent_id AND kind = 'IntentSettled') AS settle_tx
  FROM intents i WHERE origin_chain = 'evm-11155111') r
"""
COUNTS = """
SELECT json_object_agg(chain, json_build_object('events', events, 'blocks', blocks, 'from', lo, 'to', hi))
FROM (SELECT chain, sum(events) AS events, count(*) AS blocks, min(number) AS lo, max(number) AS hi
      FROM chain_blocks GROUP BY chain) c
"""


def query(sql: str):
    user = os.environ.get("POSTGRES_USER", "hypermesh")
    name = os.environ.get("POSTGRES_DB", "hypermesh")
    command = ["docker", "exec", "hm-timescaledb", "psql", "-U", user, "-d", name, "-tAc", sql]
    result = subprocess.run(command, capture_output=True, text=True, check=False)
    return json.loads(result.stdout or "null") if result.returncode == 0 else None


indexed = {row["intent"]: row for row in query(QUERY) or []}
with open("deployments/testnet-latency-2026-12-24.json") as file:
    recorded = json.load(file)["intents"]
wrong = []
for intent in recorded:
    expected = {
        "intent": intent["intent"],
        "last_event": "IntentSettled",
        "fill_chain": DOMAINS[intent["domain"]],
        "fill": intent["fill"],
        "open_tx": intent["openTx"],
        "settle_tx": intent["settleTx"],
    }
    if indexed.get(intent["intent"]) != expected:
        wrong.append({"expected": expected, "indexed": indexed.get(intent["intent"])})
report = {
    "recordedIntents": len(recorded),
    "matching": len(recorded) - len(wrong),
    "indexedIntents": len(indexed),
    "streams": query(COUNTS),
    "wrong": wrong[:3],
}
print(json.dumps(report, indent=2))
sys.exit(1 if wrong else 0)
