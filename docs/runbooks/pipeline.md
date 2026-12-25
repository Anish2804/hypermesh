# Runbook: data pipeline

Start: `make up-pipeline`, then one `hm-indexer` per chain and one `hm-sink` per database (`--help` lists the options;
`scripts/pipeline-testnet.sh` is a complete example). Metrics: `--metrics 127.0.0.1:<port>` on each process.

| Symptom | Meaning | Action |
|---|---|---|
| `hm_sink_gap` is 1, log "blocks are missing" | The sink lost messages. It keeps its last good state | Restart the indexer with `--rewind-to <newest block in chain_blocks>`. The gap closes by itself |
| `hm_sink_dead_letters_total` grows | Something else writes to the topic, or a producer is broken | Read `dead_letters.error`. If a gap follows, handle it as above |
| Indexer exits with "another indexer took over" | Two indexers run for one chain | Keep one |
| Indexer exits with "the reorg goes back further than the topic" | Wrong node or network, or a reorg older than 30 days | Check the RPC URL first, then `--rewind-to 0` |
| `hm_indexer_rpc_errors_total` grows | The node fails or limits requests | Use another node or a larger `--poll-ms` |
| Redis was emptied | No persistence by design | Nothing. The sink notices the missing position and reads the topic again |

Read a stream again from the start: stop the sink, `UPDATE chain_cursors SET next_offset = 0 WHERE chain = '…'`, start it.
The result is the same state (tested in `scripts/pipeline.sh`).
