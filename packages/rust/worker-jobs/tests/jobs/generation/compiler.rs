//! The `typst` program on the path, with what it was told to compile kept.
//!
//! One source compiles to the same bytes every time, so a test says which
//! PDF it expects by the source it is of.

use std::fs::{self, OpenOptions};
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use tokio::sync::Semaphore;

use xynolog_typst::{LandedCompile, Refused, TypstCompiler};

/// A compiler whose sources are kept in a directory of its own, which goes
/// with it.
pub struct Compiler {
    directory: PathBuf,
    pub program: TypstCompiler,
}

impl Compiler {
    pub fn recording() -> Compiler {
        static MADE: AtomicUsize = AtomicUsize::new(0);
        let directory = std::env::temp_dir().join(format!(
            "xynolog-worker-jobs-{}-{}",
            std::process::id(),
            MADE.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&directory).expect("a directory for the sources");
        let recording =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/jobs/generation/recording-typst.sh");
        symlink(on_path(), directory.join("typst")).expect("a link to the program");
        symlink(recording, directory.join("recording")).expect("a link to what keeps the sources");
        Compiler {
            program: TypstCompiler::running(
                directory.join("recording"),
                Arc::new(Semaphore::new(1)),
            ),
            directory,
        }
    }

    /// Each source it was told to compile, in order, as it was told it.
    pub fn sources(&self) -> Vec<String> {
        (0..)
            .map(|nth| self.directory.join(format!("source-{nth}")))
            .take_while(|source| source.exists())
            .map(|source| fs::read_to_string(source).expect("a source is text"))
            .collect()
    }

    /// The PDF of the nth source it compiles, from 0, weighs `bytes`, and is
    /// no document.
    pub fn weighs(&self, nth: usize, bytes: usize) {
        fs::write(
            self.directory.join(format!("weight-{nth}")),
            format!("{bytes}\n"),
        )
        .expect("the weight is told");
    }

    /// The compile of the nth source, from 0, ends only once it is let go. It
    /// is said before that compile begins: one under way may have looked.
    pub fn hold(&self, nth: usize) {
        let made = Command::new("mkfifo").arg(self.held(nth)).status();
        assert!(made.expect("mkfifo runs").success(), "the compile is held");
    }

    /// Waits for the compile to have come to where it is held.
    pub fn let_go(&self, nth: usize) {
        let held = OpenOptions::new().write(true).open(self.held(nth));
        held.expect("the compile was held");
    }

    /// The pipe the compile of the nth source waits at.
    fn held(&self, nth: usize) -> PathBuf {
        self.directory.join(format!("held-{nth}"))
    }
}

impl Drop for Compiler {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.directory);
    }
}

/// The program, by its whole path.
fn on_path() -> PathBuf {
    let path = std::env::var_os("PATH").expect("the tests have a path");
    std::env::split_paths(&path)
        .map(|directory| directory.join("typst"))
        .find(|program| program.is_file())
        .expect("the `typst` program is on the path")
}

/// The PDF `source` compiles to.
pub async fn pdf_of(source: &str) -> Vec<u8> {
    TypstCompiler::running(on_path(), Arc::new(Semaphore::new(1)))
        .compile(source)
        .await
        .expect("the compiler is run")
        .expect("the source compiles")
}

/// What the compiler says of a `source` it refuses.
pub async fn refusal_of(source: &str) -> String {
    let Err(Refused(said)) = TypstCompiler::running(on_path(), Arc::new(Semaphore::new(1)))
        .compile(source)
        .await
        .expect("the compiler is run")
    else {
        panic!("the source compiles: {source}")
    };
    said
}

/// The PDF `source` compiles to with the end of each of `claims` marked, each
/// where the source first has it, and where each mark landed, or what the
/// compiler says of the marked source.
pub async fn landing_of(source: &str, claims: &[&str]) -> Result<LandedCompile, String> {
    let ends: Vec<usize> = claims
        .iter()
        .map(|claim| {
            let (before, _) = source.split_once(claim).expect("the source has the claim");
            before.chars().count() + claim.chars().count()
        })
        .collect();
    TypstCompiler::running(on_path(), Arc::new(Semaphore::new(1)))
        .compile_landing(source, &ends)
        .await
        .expect("the compiler is run")
        .map_err(|Refused(said)| said)
}
