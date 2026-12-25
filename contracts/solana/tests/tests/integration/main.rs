#![allow(clippy::result_large_err)]
//! One integration-test binary (one link of LiteSVM) with a module per area.
mod committee;
mod cu;
mod escrow_lifecycle;
mod escrow_negative;
mod filler;
mod raydium;
mod registry;
mod shared_vectors;
mod stateful_fuzz;
