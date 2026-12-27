//! The programs that read a file: what each is, how a run of one fails, and
//! the time all that is run for one document has.

use std::fmt;
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;
use tokio::time::Instant;

/// A program as it is installed.
///
/// Its version is what the program says of itself, and is never written by
/// hand: another version reads other text out of the same file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Installed {
    pub name: &'static str,
    pub version: String,
}

/// How a run of a program came to no answer. None of it says anything of the
/// document.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProgramFailed {
    /// It could not be started.
    Unstarted(String),
    /// It ended before its answer was whole, by itself or for passing a limit
    /// of its own, or what it answered is no answer.
    Ended(String),
    /// The document had no more time, and the run was ended.
    Overdue,
}

impl fmt::Display for ProgramFailed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ProgramFailed::Unstarted(why) | ProgramFailed::Ended(why) => f.write_str(why),
            ProgramFailed::Overdue => f.write_str("the document had no more time"),
        }
    }
}

impl std::error::Error for ProgramFailed {}

/// The time that is left for everything run for one document. It passes while
/// something runs, and stands still while the document waits for its turn to
/// have something run.
#[derive(Debug)]
pub struct DocumentTime(Mutex<Duration>);

impl DocumentTime {
    pub fn of(time: Duration) -> DocumentTime {
        DocumentTime(Mutex::new(time))
    }

    /// What `run` comes to, or `Overdue` where the document's time is over
    /// first. The run is then let go of.
    pub async fn spent_on<Answer>(
        &self,
        run: impl Future<Output = Answer>,
    ) -> Result<Answer, ProgramFailed> {
        let left = *self.left();
        let began = Instant::now();
        let ended = tokio::time::timeout(left, run).await;
        let mut left = self.left();
        *left = left.saturating_sub(began.elapsed());
        ended.map_err(|_| ProgramFailed::Overdue)
    }

    pub(crate) fn add(&self, more: Duration) {
        *self.left() += more;
    }

    fn left(&self) -> MutexGuard<'_, Duration> {
        self.0.lock().expect("nothing panics while it holds this")
    }
}
