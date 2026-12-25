//! `hm-strategies`: allowed strategies only: atomic arbitrage, backruns of state changes that
//! already happened, liquidations (ADR-0002). Nothing here reads pending transactions.
#![deny(clippy::float_arithmetic)]

pub mod arbitrage;
pub mod market;
