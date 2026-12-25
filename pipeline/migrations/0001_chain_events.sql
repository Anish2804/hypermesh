-- Tables of the TimescaleDB sink (docs/specs/pipeline.md).
CREATE EXTENSION IF NOT EXISTS timescaledb;

-- Position of the sink in each chain's topic. Updated in the transaction that writes the rows.
CREATE TABLE chain_cursors (
    chain       text PRIMARY KEY,
    next_offset bigint NOT NULL,
    -- Offset of the first message that didn't connect, while blocks are missing.
    gap_offset  bigint,
    updated_at  timestamptz NOT NULL DEFAULT now()
);

-- Canonical blocks of each stream. Blocks without events may be absent; prev_number links them.
CREATE TABLE chain_blocks (
    chain       text NOT NULL,
    number      bigint NOT NULL,
    hash        bytea NOT NULL CHECK (octet_length(hash) = 32),
    prev_number bigint,
    block_time  timestamptz NOT NULL,
    events      integer NOT NULL,
    PRIMARY KEY (chain, number)
);

CREATE TABLE chain_events (
    chain        text NOT NULL,
    block_number bigint NOT NULL,
    event_index  integer NOT NULL,
    block_time   timestamptz NOT NULL,
    tx           bytea NOT NULL,
    emitter      bytea NOT NULL,
    kind         text NOT NULL,
    intent_id    bytea,
    account      bytea,
    data         jsonb NOT NULL,
    -- When the indexer read the block, and when the row was written. For latency, not for replays.
    observed_at  timestamptz NOT NULL,
    ingested_at  timestamptz NOT NULL DEFAULT clock_timestamp(),
    PRIMARY KEY (chain, block_number, event_index, block_time)
);
SELECT create_hypertable('chain_events', by_range('block_time', INTERVAL '7 days'));
CREATE INDEX chain_events_intent ON chain_events (intent_id, block_time) WHERE intent_id IS NOT NULL;

-- Messages no consumer could read, with the bytes, so they can be inspected and replayed.
CREATE TABLE dead_letters (
    topic       text NOT NULL,
    msg_offset  bigint NOT NULL,
    error       text NOT NULL,
    payload     bytea NOT NULL,
    received_at timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (topic, msg_offset)
);

-- One row per opened intent with its origin status and destination fill.
CREATE VIEW intents AS
SELECT o.chain AS origin_chain,
       o.intent_id,
       o.account AS user_address,
       o.data AS order_terms,
       o.block_time AS opened_at,
       last.kind AS last_event,
       last.block_time AS last_event_at,
       fill.chain AS fill_chain,
       fill.account AS fill_solver,
       fill.data AS fill,
       fill.block_time AS filled_at
FROM chain_events o
JOIN LATERAL (
    SELECT e.kind, e.block_time FROM chain_events e
    WHERE e.intent_id = o.intent_id AND e.chain = o.chain
    ORDER BY e.block_number DESC, e.event_index DESC LIMIT 1
) last ON true
LEFT JOIN LATERAL (
    -- Anyone can record a fill of any intent, so only the fill the origin settled counts.
    SELECT f.chain, f.account, f.data, f.block_time FROM chain_events f
    JOIN chain_events s ON s.intent_id = f.intent_id AND s.kind = 'IntentSettled' AND s.chain = o.chain
    WHERE f.intent_id = o.intent_id AND f.kind = 'IntentFilled'
      AND f.data ->> 'destinationTxRef' = s.data ->> 'destinationTxRef'
    LIMIT 1
) fill ON true
WHERE o.kind = 'IntentOpened';
