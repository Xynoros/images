//! The allocator: its own count of what is in use, which is the heap gauge's
//! `used`, and how soon it gives back what is not.

use std::time::Duration;
use tikv_jemalloc_ctl::{Access, AsName, Error, arenas, epoch};

/// Bytes allocated and not yet freed, as of jemalloc's latest epoch.
pub fn in_use() -> usize {
    let _ = epoch::advance();
    tikv_jemalloc_ctl::stats::allocated::read().unwrap_or(0)
}

/// Have the allocator give memory back to the system once it was let go for as
/// long as `kept`. By itself it keeps it for ten seconds, in case as much is asked
/// for again. Each arena has a setting of its own, which a new one takes from the
/// default.
pub fn give_back_after(kept: Duration) -> Result<(), Error> {
    let kept = kept.as_millis() as isize;
    "arenas.dirty_decay_ms\0".name().write(kept)?;
    epoch::advance()?;
    for arena in 0..arenas::narenas::read()? {
        if format!("arena.{arena}.initialized\0").name().read()? {
            format!("arena.{arena}.dirty_decay_ms\0")
                .name()
                .write(kept)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_arena_is_told_when_to_give_memory_back_and_so_is_one_made_later() {
        let made = || -> u32 { "arenas.create\0".name().read().expect("an arena is made") };
        let kept = |key: String| -> isize { key.name().read().expect("it says") };
        let earlier = [made(), made()];
        give_back_after(Duration::from_millis(1234)).expect("it is told");
        for arena in [0, earlier[0], earlier[1], made()] {
            let key = format!("arena.{arena}.dirty_decay_ms\0");
            assert_eq!(kept(key), 1234, "arena {arena} of {earlier:?}");
        }
    }
}
