# Data pipeline: spec

Code: `pipeline/kafka` (`hm-stream`: schema, wire format, link rule), `pipeline/indexer` (`hm-indexer`),
`pipeline/consumers` (`hm-sink`), `pipeline/migrations`, `pipeline/e2e` (tests). Decisions: ADR-0026.

```mermaid
flowchart LR
  C[EVM / Solana / Sui node] --> I[hm-indexer, one per chain]
  I -- transaction --> K[(Kafka: one topic, one partition per chain)]
  I -. reads its own position .-> K
  I & T & R -.-> S[schema registry]
  K --> T[hm-sink timescale] --> TS[(TimescaleDB: full history, dead letters)]
  K --> R[hm-sink redis] --> RD[(Redis: recent blocks)]
```

## Messages
Topic `<prefix>.chain.<chain>.v1`, chain is `evm-<chain id>`, `solana-<domain>` or `sui-<domain>`. Confluent wire format,
protobuf `ChainRecord` (`pipeline/kafka/proto`). Two kinds:
- **Block**: all indexed events of one block, with the block's id and the id of the **previous block in the stream**.
  Blocks without events may be left out, so the previous block isn't always the parent.
- **Rollback**: everything after a named block is no longer on the chain.

## Link rule
A consumer holds a list of blocks and applies each message as follows (`hm_stream::link` is the reference; both sinks
implement it on their own storage):
| Message | Condition | Effect |
|---|---|---|
| Block | already held | none (duplicate) |
| Block | names a held block as previous | remove everything after that block, then add |
| Block | has no previous block | remove everything, then add: it is the first of the stream |
| Rollback | target is held, or there is none | remove everything after the target |
| any | otherwise | **gap**: state unchanged, offset recorded, alarm |

So a lost message can't go unnoticed, and applying the topic again from any earlier point ends in the same state.

## Guarantees and how they are reached
| Failure | Mechanism |
|---|---|
| Indexer crash | Messages are written in Kafka transactions. On restart the indexer reads the end of its topic, which is its only state |
| Two indexers of one chain | Same transactional id: Kafka fences the older one, which exits at its next write |
| Sink crash | The position is stored with the data, in one SQL transaction or one Lua script. Kafka consumer offsets aren't used |
| Two sinks on one database | The position is compared before each write. The one that is behind starts over from the stored position |
| Reorg | Rollback to the newest block that is still on the chain. The last 1,024 blocks are searched first, then the topic |
| Unusable message | Bytes and reason go to `dead_letters`, the stream continues. The indexer uses the same check when it reads its topic |
| Lost messages | Gap alarm (`hm_sink_gap`, `chain_cursors.gap_offset`). Repair: `hm-indexer --rewind-to <block> …` |
| Incompatible schema | `FULL_TRANSITIVE` compatibility: the registry refuses it, and the indexer publishes nothing until it is fixed |

## Reading the chains
- **EVM:** from the first confirmation. The last 32 blocks are read one by one, with logs requested by block hash. Older
  blocks are read as ranges, and the range counts only if its end block was canonical before and after the request.
- **Solana:** finalized slots. Fills are read from the fill record accounts, because nodes cut off long logs.
- **Sui:** certified checkpoints. A range counts only if the node says it scanned all of it.
- Solana and Sui publish an empty block every 10 s when nothing happens, to move the tip.
- A node that refuses some requests slows the indexer down but doesn't undo what was already read.

## Stores
- **TimescaleDB:** `chain_blocks`, `chain_events` (hypertable), `events_hourly` (continuous aggregate), `dead_letters`, and
  the view `intents`, which joins an intent's origin events with the fill that settled it.
- **Redis:** the newest 10,000 blocks or 50,000 events per chain. The sink trims it itself, so the server must not evict
  (`noeviction`). After data loss it is rebuilt from the topic.

## Limits
- One broker and one replica locally: losing the Kafka volume loses the topic. The chain is the backup (`--rewind-to 0`).
- Messages are kept 30 days. A new TimescaleDB after that needs a rewind; until then it reports a gap.
- During a full replay readers can briefly see blocks of old forks.
- The indexer trusts its node. A lying node can hide events (T15 in THREAT_MODEL.md).
- Escrow admin events and registry events are stored as raw logs.
