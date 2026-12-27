//! How long the Archivist, as a process, keeps memory that was let go: as its
//! allocator says itself when the process ends.

use serde_json::Value;
use std::process::Command;

/// It is told no document, so it ends as soon as it has begun.
#[test]
fn memory_is_kept_for_a_tenth_of_a_second() {
    let ran = Command::new(env!("CARGO_BIN_EXE_xynolog-archivist"))
        .env_clear()
        .env("_RJEM_MALLOC_CONF", "stats_print:true,stats_print_opts:J")
        .output()
        .expect("the Archivist runs");
    let said = String::from_utf8(ran.stderr).expect("it is text");
    let (_, said) = said.split_once('{').expect("the allocator says how it is");
    let said = format!("{{{said}");
    let said = serde_json::Deserializer::from_str(&said).into_iter::<Value>();
    let said = said.map(|said| said.expect("it is JSON")).next();
    let said = &said.expect("there is one")["jemalloc"];

    assert_eq!(said["arenas"]["dirty_decay_ms"], 100, "that of a new arena");
    let arenas = said["stats.arenas"].as_object().expect("each arena's");
    let arenas = arenas
        .iter()
        .filter(|(name, _)| name.parse::<u32>().is_ok());
    let kept: Vec<_> = arenas.map(|(_, arena)| &arena["dirty_decay_ms"]).collect();
    assert!(!kept.is_empty(), "there is an arena");
    assert!(kept.iter().all(|kept| **kept == 100), "{kept:?}");
}
