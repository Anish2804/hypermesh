//! `hm-evm-sim`: exact Uniswap v2 and v3 swap math without allocations, and transaction simulation
//! in revm.
//!
//! The math finds candidates quickly. revm runs the real contracts and has the last word. The tests
//! compare the two on the bytecode of mainnet pools.
#![deny(clippy::float_arithmetic)]

pub mod v2;
pub mod v3;
pub mod vm;
