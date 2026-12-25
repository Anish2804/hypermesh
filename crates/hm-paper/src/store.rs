//! Sessions, decisions and fills in TimescaleDB.

use sqlx::postgres::PgPoolOptions;
use sqlx::{PgPool, Postgres, QueryBuilder};

use crate::engine::{Decision, Fill, Settings, Summary};

/// Rows per statement, below Postgres' limit of 65,535 parameters.
const BATCH: usize = 5_000;

/// One session in the database.
#[derive(Debug)]
pub struct Store {
    pool: PgPool,
    session: i64,
    fills: i32,
}

impl Store {
    /// Connects, applies the migrations and starts a session. `label` is `PAPER` or `REPLAY`.
    pub async fn start(url: &str, label: &str, settings: &Settings) -> Result<Self, sqlx::Error> {
        let pool = PgPoolOptions::new().max_connections(2).connect(url).await?;
        sqlx::migrate!("../../pipeline/migrations")
            .run(&pool)
            .await?;
        let session = sqlx::query_scalar(
            "INSERT INTO paper_sessions (label, settings) VALUES ($1, $2) RETURNING id",
        )
        .bind(label)
        .bind(sqlx::types::Json(settings))
        .fetch_one(&pool)
        .await?;
        Ok(Self {
            pool,
            session,
            fills: 0,
        })
    }

    /// Number of this session.
    pub fn session(&self) -> i64 {
        self.session
    }

    /// Adds what is new, all or nothing.
    pub async fn add(&mut self, decisions: &[Decision], fills: &[Fill]) -> Result<(), sqlx::Error> {
        if decisions.is_empty() && fills.is_empty() {
            return Ok(());
        }
        let mut tx = self.pool.begin().await?;
        for part in decisions.chunks(BATCH) {
            let mut query = QueryBuilder::<Postgres>::new(
                "INSERT INTO paper_decisions (session, at_ns, action, edge_sell, edge_buy, equity, position) ",
            );
            query.push_values(part, |mut row, d| {
                row.push_bind(self.session)
                    .push_bind(d.ts)
                    .push_bind(d.action.name())
                    .push_bind(d.edges[0])
                    .push_bind(d.edges[1])
                    .push_bind(d.equity)
                    .push_bind(d.position);
            });
            query.build().execute(&mut *tx).await?;
        }
        let mut number = self.fills;
        for part in fills.chunks(BATCH) {
            let mut query = QueryBuilder::<Postgres>::new(
                "INSERT INTO paper_fills (session, number, at_ns, kind, direction, price, qty, cost, cash) ",
            );
            query.push_values(part, |mut row, f| {
                row.push_bind(self.session)
                    .push_bind(number)
                    .push_bind(f.ts)
                    .push_bind(f.kind.name())
                    .push_bind(if f.dir > 0 { 1_i16 } else { -1 })
                    .push_bind(f.price)
                    .push_bind(f.qty)
                    .push_bind(f.cost)
                    .push_bind(f.cash);
                number += 1;
            });
            query.build().execute(&mut *tx).await?;
        }
        tx.commit().await?;
        self.fills = number;
        Ok(())
    }

    /// Ends the session.
    pub async fn finish(&self, summary: &Summary) -> Result<(), sqlx::Error> {
        sqlx::query(
            "UPDATE paper_sessions SET ended_at = now(), halt = $2, profit = $3, hash = $4 WHERE id = $1",
        )
        .bind(self.session)
        .bind(summary.halted.map(|stop| stop.to_string()))
        .bind(summary.profit)
        .bind(format!("{:016x}", summary.hash))
        .execute(&self.pool)
        .await?;
        Ok(())
    }
}
