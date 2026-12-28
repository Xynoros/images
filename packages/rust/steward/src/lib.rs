//! The Steward: it holds the record to its rules, and asks the job queue for
//! what is lacking, as protocol/contract/STEWARD.md states it.
//!
//! What it decides is apart from how it comes to know: `rules`, `look`,
//! `jobs` and `job_id` read no record and no queue, and each is held to
//! Protocol's table of it. `known` is what it has heard and is to look at,
//! and `steward` what reads and asks.

#![forbid(unsafe_code)]

#[cfg(test)]
mod following_cases;
pub mod job_id;
pub mod jobs;
mod known;
#[cfg(test)]
mod log_cases;
pub mod look;
pub mod rules;
mod steward;

pub use steward::{Outcome, Steward, channels};
