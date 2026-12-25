//! `hm-paper`: the strategy of docs/specs/backtester.md on live market data. Fills are simulated; there
//! is no code here that could place an order.
#![deny(clippy::float_arithmetic)]

pub mod engine;
pub mod feed;
pub mod log;
pub mod store;
