//! What the parts of a rebuild took. For a measurement: it is not to be merged.

use std::collections::BTreeMap;
use std::sync::Mutex;
use std::time::Instant;

static PARTS: Mutex<Vec<(&str, f64)>> = Mutex::new(Vec::new());

/// Do `part`, and note how long it took.
pub fn timed<T>(name: &'static str, part: impl FnOnce() -> T) -> T {
    let began = Instant::now();
    let done = part();
    noted(name, began);
    done
}

/// Note how long a part took that has ended.
pub fn noted(name: &'static str, began: Instant) {
    let took = began.elapsed().as_secs_f64();
    PARTS.lock().expect("no part panics").push((name, took));
}

/// Each part so far, in seconds.
pub fn parts() -> Vec<(&'static str, f64)> {
    PARTS.lock().expect("no part panics").clone()
}

/// How often something was done, how long that took in all, and the longest.
static TALLIES: Mutex<BTreeMap<&str, (u64, f64, f64)>> = Mutex::new(BTreeMap::new());

/// Do `one` of many, and count it and what it took.
pub fn tallied<T>(name: &'static str, one: impl FnOnce() -> T) -> T {
    let began = Instant::now();
    let done = one();
    let took = began.elapsed().as_secs_f64();
    let mut tallies = TALLIES.lock().expect("nothing tallied panics");
    let tally = tallies.entry(name).or_default();
    *tally = (tally.0 + 1, tally.1 + took, tally.2.max(took));
    done
}

/// Each tally: how many, seconds in all, and the longest in seconds.
pub fn tallies() -> BTreeMap<&'static str, (u64, f64, f64)> {
    TALLIES.lock().expect("nothing tallied panics").clone()
}
