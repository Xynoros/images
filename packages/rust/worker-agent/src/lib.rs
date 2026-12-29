//! The Worker's agent at each knowledge base (protocol/contract/WORKER-SERVICE.md):
//! it is listed there, claims the jobs its engines are for, has each done
//! (`xynolog_worker_jobs`), and says how it ended.
//!
//! What an engine does its jobs with is behind a trait, and nothing here names
//! what is behind one: the binary hands over the drivers its document names.

#![forbid(unsafe_code)]

pub mod agent;
pub mod engine;
mod held_job;
mod interruptions;
pub mod knowledge_base;
mod said;
mod telemetry;
#[cfg(any(test, feature = "testing"))]
pub mod testing;
#[cfg(test)]
mod tests;
pub mod unserved;
