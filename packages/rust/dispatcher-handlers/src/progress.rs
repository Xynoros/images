//! What holders report of their progress: the latest report of each attempt,
//! recorded no more often than the queue's document says (JOBS.md
//! § `job:report-progress`).

use std::collections::HashMap;
use std::time::Duration;
use tokio::time::Instant;
use xynolog::types::{JobAttempt, JobId, JobProgress, UserId};

/// A report, and whose it is.
#[derive(Debug, Clone, PartialEq)]
pub struct Report {
    pub holder: UserId,
    pub attempt: JobAttempt,
    pub progress: JobProgress,
}

/// The reports that wait, each until as long has passed since the one last
/// recorded of its job as is to pass between two.
#[derive(Debug)]
pub struct Reports {
    every: Duration,
    recorded: HashMap<JobId, Instant>,
    waiting: HashMap<JobId, Report>,
}

impl Reports {
    pub fn new(every: Duration) -> Reports {
        Reports {
            every,
            recorded: HashMap::new(),
            waiting: HashMap::new(),
        }
    }

    /// A report of a job: given back where it is to be recorded now. Where it
    /// comes too soon it waits, in place of any that waits already.
    pub fn take(&mut self, id: &JobId, report: Report) -> Option<Report> {
        let every = self.every;
        self.recorded.retain(|_, at| at.elapsed() < every);
        if !self.recorded.contains_key(id) {
            self.waiting.remove(id);
            return Some(report);
        }
        self.waiting.insert(id.clone(), report);
        None
    }

    /// A report of the job is recorded.
    pub fn recorded(&mut self, id: &JobId) {
        self.recorded.insert(id.clone(), Instant::now());
    }

    /// What waits of this attempt at the job.
    pub fn of(&self, id: &JobId, holder: &UserId, attempt: JobAttempt) -> Option<&JobProgress> {
        self.waiting
            .get(id)
            .filter(|report| report.holder == *holder && report.attempt == attempt)
            .map(|report| &report.progress)
    }

    /// The attempt is over: what waits of it is recorded with its end, and
    /// never on the next.
    pub fn over(&mut self, id: &JobId) {
        self.waiting.remove(id);
    }

    /// When the first of those that wait is to be recorded.
    pub fn next_due(&self) -> Option<Instant> {
        self.waiting.keys().map(|id| self.due(id)).min()
    }

    fn due(&self, id: &JobId) -> Instant {
        self.recorded
            .get(id)
            .map_or_else(Instant::now, |at| *at + self.every)
    }

    /// Those that have waited long enough, which wait no more.
    pub fn all_due(&mut self) -> Vec<(JobId, Report)> {
        let now = Instant::now();
        let due: Vec<JobId> = self
            .waiting
            .keys()
            .filter(|id| self.due(id) <= now)
            .cloned()
            .collect();
        due.into_iter()
            .filter_map(|id| Some((id.clone(), self.waiting.remove(&id)?)))
            .collect()
    }
}
