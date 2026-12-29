//! What the Xynolog gateway answers: it authenticates, validates frames against
//! the spec, stamps who sent them, relays them over the signal plane, keeps the
//! reply records, replays missed events from the Archivist, and pipes bytes to
//! and from it. Everything it serves is what protocol/specs/ declares.
//!
//! It is handed the plane, and names no broker: CI holds that none is among
//! this crate's dependencies.

#![forbid(unsafe_code)]
#![cfg_attr(
    not(test),
    deny(
        clippy::arithmetic_side_effects,
        clippy::indexing_slicing,
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic
    )
)]

pub mod app;
pub mod archivist;
pub mod composition;
mod emit_keys;
pub mod http;
mod ledger;
pub mod limits;
pub mod metrics;
mod principal;
pub mod rates;
pub mod refusals;
pub mod routes;
mod stream_counts;
#[cfg(test)]
mod testing;
pub mod tokens;
