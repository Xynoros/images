//! What the tests of the agent share with those of the binary that puts it to
//! work.
//!
//! Behind the `testing` feature, which tests turn on and no binary does.

use std::path::PathBuf;
use std::sync::Arc;

use serde_json::{Value, json};
use tokio::sync::Semaphore;
use xynolog_pdf_text::scripted::{ENGINE, READER};
use xynolog_typst::TypstCompiler;

/// The compiler of a job that makes no PDF.
pub fn no_compiler() -> TypstCompiler {
    TypstCompiler::running(
        PathBuf::from("/no/compiler/is/here"),
        Arc::new(Semaphore::new(1)),
    )
}

/// The jobs that write a resource, as an entry of a knowledge base's `engines`
/// offers an engine them.
pub fn generations() -> Value {
    json!({ "jobType": "yield", "params": { "yields": "resource" } })
}

/// The jobs that give a PDF its text, as an engine that reads PDFs claims them.
pub fn texts() -> Value {
    json!({
        "jobType": "yield",
        "params": { "yields": "anchored-text", "mediaType": "application/pdf" },
    })
}

/// What a job is said to be done with by an engine that reads files.
pub fn both_programs() -> Value {
    json!([
        { "name": READER, "version": "1.0" },
        { "name": ENGINE, "version": "1.0" },
    ])
}
