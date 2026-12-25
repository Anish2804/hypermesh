-- Paper trading (docs/specs/backtester.md). Simulated: no row here is a real trade.
-- Prices and money in 1e-8 USDC, amounts in 1e-8 ETH.
CREATE TABLE paper_sessions (
    id         bigint GENERATED ALWAYS AS IDENTITY PRIMARY KEY,
    -- PAPER: live market data. REPLAY: a recorded event log.
    label      text NOT NULL CHECK (label IN ('PAPER', 'REPLAY')),
    settings   jsonb NOT NULL,
    started_at timestamptz NOT NULL DEFAULT now(),
    ended_at   timestamptz,
    -- Why trading stopped before the end, and what the session made.
    halt       text,
    profit     bigint,
    hash       text
);

CREATE TABLE paper_decisions (
    session   bigint NOT NULL REFERENCES paper_sessions ON DELETE CASCADE,
    at_ns     bigint NOT NULL,
    action    text NOT NULL,
    -- Expected profit in ppm of selling and of buying ETH in the pool, after costs.
    edge_sell bigint,
    edge_buy  bigint,
    equity    bigint NOT NULL,
    position  bigint NOT NULL,
    PRIMARY KEY (session, at_ns)
);

CREATE TABLE paper_fills (
    session   bigint NOT NULL REFERENCES paper_sessions ON DELETE CASCADE,
    number    integer NOT NULL,
    at_ns     bigint NOT NULL,
    kind      text NOT NULL,
    direction smallint NOT NULL,
    price     bigint NOT NULL,
    qty       bigint NOT NULL,
    cost      bigint NOT NULL,
    cash      bigint NOT NULL,
    PRIMARY KEY (session, number)
);
