-- no-transaction
CREATE MATERIALIZED VIEW events_hourly
WITH (timescaledb.continuous, timescaledb.materialized_only = false) AS
SELECT time_bucket(INTERVAL '1 hour', block_time) AS hour, chain, kind, count(*) AS events
FROM chain_events
GROUP BY 1, 2, 3
WITH NO DATA;
