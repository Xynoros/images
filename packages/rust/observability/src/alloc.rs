//! The allocator's own count of what is in use: the heap gauge's `used`.

/// Bytes allocated and not yet freed, as of jemalloc's latest epoch.
pub fn in_use() -> usize {
    let _ = tikv_jemalloc_ctl::epoch::advance();
    tikv_jemalloc_ctl::stats::allocated::read().unwrap_or(0)
}

/// Give what is let go back to the system at once. For a measurement: it is not to
/// be merged.
pub fn give_back_at_once() {
    use tikv_jemalloc_ctl::{Access, AsName, arenas};
    let now = |key: String| key.name().write(0isize);
    now("arenas.dirty_decay_ms\0".to_owned()).expect("jemalloc takes it for new arenas");
    let arenas = arenas::narenas::read().expect("jemalloc says how many arenas there may be");
    let set = (0..arenas).filter(|arena| now(format!("arena.{arena}.dirty_decay_ms\0")).is_ok());
    println!("{} arenas of {arenas} give back at once", set.count());
}
