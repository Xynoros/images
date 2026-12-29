//! What the Archivist answers (protocol/contract/ARCHIVIST.md): the channels it
//! takes commands and reads on, the events it appends and publishes, and its
//! HTTP surface. The binary signs in, opens the record and hands it over.

#![forbid(unsafe_code)]

mod anchored;
pub mod archivist;
mod browse;
pub mod bus;
pub mod commands;
mod content;
mod conversations;
mod jobs;
mod locks;
mod representations;
pub mod serve;
pub mod surface;

// The binary's allocator: a test reads its count of the most a thread held.
#[cfg(test)]
#[global_allocator]
static ALLOCATOR: tikv_jemallocator::Jemalloc = tikv_jemallocator::Jemalloc;
