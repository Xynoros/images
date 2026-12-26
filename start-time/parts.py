#!/usr/bin/env python3
"""parts.py SOURCE: have the Archivist in SOURCE time the parts of its rebuild, and say them with its memory."""

import sys
from pathlib import Path

record = Path(sys.argv[1]) / "archivist/record/src"

NAMES = [
    "streams found",
    "event files listed",
    "event files read",
    "events parsed",
    "views built",
    "views made right",
    "index made right",
    "of the index: what does not belong deleted",
    "of both: held files read and compared",
    "of both: files written",
    "view files listed",
]


def timed(name, work):
    return f"crate::parts::timed({NAMES.index(name)}, || {work})"


def change(file, *changes):
    path = record / file
    text = path.read_text()
    for before, after in changes:
        if text.count(before) != 1:
            raise SystemExit(f"{file} has this {text.count(before)} times, not once:\n{before}")
        text = text.replace(before, after)
    path.write_text(text)


change("record.rs",
    ("        let streams = self.log.streams()?;\n", f"        let streams = {timed('streams found', 'self.log.streams()')}?;\n"),
    ("let Some(view) = view::build(id, events) else", f"let Some(view) = {timed('views built', 'view::build(id, events)')} else"),
    ("let path = self.views.save_if_changed(id, &view)?;", f"let path = {timed('views made right', 'self.views.save_if_changed(id, &view)')}?;"),
    ("in self.index.rebuild(&held)? {", f"in {timed('index made right', 'self.index.rebuild(&held)')}? {{"),
    ("        let files = self.views.files().unwrap_or_else(", f"        let before = crate::parts::memory(\"VmRSS\");\n        let files = {timed('view files listed', 'self.views.files()')}.unwrap_or_else("),
    ("                rebuilt.reaped.push(path);\n            }\n        }\n        Ok(rebuilt)\n", "                rebuilt.reaped.push(path);\n            }\n        }\n        crate::parts::say(before);\n        Ok(rebuilt)\n"),
)
change("log.rs",
    ("        for number in self.files(&dir)? {\n            Log::read_file(", f"        for number in {timed('event files listed', 'self.files(&dir)')}? {{\n            Log::read_file("),
    ("        let held = match std::fs::read(path) {\n            Ok(held) => held,\n            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),", f"        let held = match {timed('event files read', 'std::fs::read(path)')} {{\n            Ok(held) => held,\n            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),"),
    ("            match event_in(line) {\n                Some(event) => into.events.push(event),", f"            match {timed('events parsed', 'event_in(line)')} {{\n                Some(event) => into.events.push(event),"),
)
change("index.rs",
    ("        sweep(\n            &self.dir,\n            &held.keys().map(|place| self.path(place)).collect(),\n        )?;\n", f"        {timed('of the index: what does not belong deleted', 'sweep(&self.dir, &held.keys().map(|place| self.path(place)).collect())')}?;\n"),
)
change("lib.rs",
    ("""    let same_size = std::fs::symlink_metadata(path)
        .is_ok_and(|held| held.is_file() && held.len() == text.len() as u64);
    if same_size && std::fs::read(path).is_ok_and(|held| held == text.as_bytes()) {
        return Ok(());
    }
    write_whole(path, text)
""", f"""    let same = {timed('of both: held files read and compared', '{ let same_size = std::fs::symlink_metadata(path).is_ok_and(|held| held.is_file() && held.len() == text.len() as u64); same_size && std::fs::read(path).is_ok_and(|held| held == text.as_bytes()) }')};
    if same {{
        return Ok(());
    }}
    {timed('of both: files written', 'write_whole(path, text)')}
"""),
)
library = record / "lib.rs"
library.write_text(library.read_text() + """
pub mod parts {
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::Instant;

    const NAMES: [&str; COUNT] = NAMED;
    static SPENT: [AtomicU64; COUNT] = [const { AtomicU64::new(0) }; COUNT];

    pub fn timed<T>(part: usize, work: impl FnOnce() -> T) -> T {
        let began = Instant::now();
        let done = work();
        SPENT[part].fetch_add(began.elapsed().as_nanos() as u64, Ordering::Relaxed);
        done
    }

    /// In megabytes.
    pub fn memory(what: &str) -> u64 {
        let status = std::fs::read_to_string("/proc/self/status").expect("Linux says");
        let line = status.lines().find(|line| line.starts_with(what)).expect("it says this");
        line.split_whitespace().nth(1).expect("a number").parse::<u64>().expect("a number") / 1024
    }

    pub fn say(before: u64) {
        let seconds: serde_json::Map<String, serde_json::Value> = NAMES
            .iter()
            .zip(&SPENT)
            .map(|(name, spent)| ((*name).to_owned(), serde_json::json!(spent.load(Ordering::Relaxed) as f64 / 1e9)))
            .collect();
        println!("{}", serde_json::json!({
            "message": "Parts of the rebuild",
            "seconds": seconds,
            "megabytes": { "before the views are listed": before, "at most": memory("VmHWM") },
        }));
    }
}
""".replace("COUNT", str(len(NAMES))).replace("NAMED", "[" + ", ".join(f'"{name}"' for name in NAMES) + "]"))
