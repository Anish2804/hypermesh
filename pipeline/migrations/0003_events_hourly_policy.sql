-- A reorg changes rows that are already aggregated. TimescaleDB tracks those changes, and the policy
-- recomputes the affected hours of the last 30 days.
SELECT add_continuous_aggregate_policy('events_hourly',
    start_offset => INTERVAL '30 days', end_offset => INTERVAL '1 hour', schedule_interval => INTERVAL '10 minutes');
