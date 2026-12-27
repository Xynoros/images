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

// jemalloc, not musl's malloc: under load musl's is the gateway's bottleneck
// (gateway/bench/load.sh measures the difference, docs/TESTING.md has it).
#[global_allocator]
static ALLOCATOR: tikv_jemallocator::Jemalloc = tikv_jemallocator::Jemalloc;

fn main() {
    xynolog_service::program::exit_with(xynolog_gateway::app::boot);
}
