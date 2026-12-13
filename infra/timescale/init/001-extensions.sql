-- Runs once on first container start (empty volume). Schema/hypertables live in
-- pipeline/migrations and are applied by the migration tool from Phase 6.
CREATE EXTENSION IF NOT EXISTS timescaledb;
