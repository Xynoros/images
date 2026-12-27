//! What is in memory at each step of a large stream's rebuild. For a measurement:
//! it is not to be merged.

use serde_json::json;
use tikv_jemalloc_ctl::{epoch, stats};

/// Log what is in memory now, in MB: what the program has allocated, the pages
/// that is in, what the allocator holds of the system's memory, and the most the
/// process ever had.
pub fn said(when: &str) {
    let mb = |bytes: usize| bytes / 1_000_000;
    epoch::advance().expect("jemalloc tells");
    let status = std::fs::read_to_string("/proc/self/status").expect("Linux tells");
    let most = status
        .lines()
        .find_map(|line| {
            line.strip_prefix("VmHWM:")?
                .trim()
                .strip_suffix(" kB")?
                .parse::<usize>()
                .ok()
        })
        .expect("Linux tells the most");
    xynolog_logging::info(
        "Memory",
        json!({
            "component": "archivist",
            "when": when,
            "allocated": mb(stats::allocated::read().expect("jemalloc tells")),
            "active": mb(stats::active::read().expect("jemalloc tells")),
            "resident": mb(stats::resident::read().expect("jemalloc tells")),
            "most": most * 1024 / 1_000_000,
        }),
    );
}
