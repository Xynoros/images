//! The PDFium the program is linked against is the build this crate's
//! pdfium.json pins, and the reader's version names it, and the pdfium-render
//! the workspace's Cargo.lock locks.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::sync::Semaphore;
use xynolog_pdf_text::pdf_reader::PdfReader;
use xynolog_pdfium_reader::PdfiumReader;

/// The build this crate's pdfium.json pins.
fn pinned_build() -> u64 {
    let pin: serde_json::Value =
        serde_json::from_str(include_str!("../pdfium.json")).expect("pdfium.json is JSON");
    pin["build"].as_u64().expect("pdfium.json pins a build")
}

/// The version of a package the workspace's Cargo.lock locks: the one, or
/// failing.
fn locked(package: &str) -> String {
    let lock = Path::new(env!("CARGO_MANIFEST_DIR")).join("../Cargo.lock");
    let text = std::fs::read_to_string(&lock)
        .unwrap_or_else(|error| panic!("{} reads: {error}", lock.display()));
    let named = format!("name = \"{package}\"\n");
    let versions: Vec<&str> = text
        .split("[[package]]\n")
        .filter_map(|entry| entry.strip_prefix(&named))
        .filter_map(|rest| rest.lines().next())
        .filter_map(|line| line.strip_prefix("version = \"")?.strip_suffix('"'))
        .collect();
    let [version] = versions.as_slice() else {
        panic!("Cargo.lock locks {package} at {versions:?}, and not at one version");
    };
    (*version).to_owned()
}

#[tokio::test]
async fn its_version_is_the_pinned_pdfium_s_and_the_locked_pdfium_render_s() {
    let reader = PdfiumReader::running(
        PathBuf::from(env!("CARGO_BIN_EXE_xynolog-pdfium")),
        Arc::new(Semaphore::new(1)),
    );
    let program = reader.installed().await.expect("the program answers");
    assert_eq!(program.name, "pdfium");
    let (pdfium, binding) = program
        .version
        .split_once('+')
        .unwrap_or_else(|| panic!("{program:?} names no binding"));
    let version: Vec<&str> = pdfium.split('.').collect();
    let [_, _, build, _] = version.as_slice() else {
        panic!("{program:?} names no MAJOR.MINOR.BUILD.PATCH");
    };
    assert_eq!(*build, pinned_build().to_string(), "{program:?}");
    assert_eq!(
        binding,
        format!("pdfium-render-{}", locked("pdfium-render")),
        "{program:?}"
    );
}
