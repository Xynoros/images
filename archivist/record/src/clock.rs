//! What the parts of a rebuild took. For a measurement: it is not to be merged.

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
