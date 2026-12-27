//! Every job the queue has, as far as the Steward goes by them (STEWARD.md
//! § When it looks), and how much a rule asks for by them (§ When a rule
//! pauses).

use jiff::Timestamp;
use std::collections::BTreeMap;
use xynolog::types::{FailureClass, JobId, ResourceId};

/// How a job ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum End {
    /// It completed. Its result names the content it is about, by its
    /// checksum, where it is of one.
    Completed {
        content_checksum: Option<String>,
    },
    Failed(Option<FailureClass>),
    Cancelled,
}

impl End {
    /// Whether it failed for a passing reason: nothing says it would again.
    pub fn is_passing_failure(&self) -> bool {
        match self {
            End::Failed(class) => match class {
                None | Some(FailureClass::Transient) => true,
                Some(FailureClass::Deterministic | FailureClass::Withheld) => false,
            },
            End::Completed { .. } | End::Cancelled => false,
        }
    }
}

/// How a job stands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum State {
    Pending,
    /// A worker has it, and may have been asked to stop.
    Running {
        stop_asked: bool,
    },
    Ended {
        at: Timestamp,
        how: End,
    },
}

/// A job the queue has.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeldJob {
    pub id: JobId,
    /// Of two copies of a job, the one of the higher revision is the later.
    pub revision: u64,
    pub resource_id: ResourceId,
    /// The name of the rule that asked for it; none where its requester did.
    pub rule: Option<String>,
    /// Whether it annotates its resource.
    pub is_mark: bool,
    pub state: State,
}

impl HeldJob {
    /// Whether it may still do what it is for: it is open as the queue takes
    /// it (JOBS.md § What a claim passes over).
    pub fn is_open(&self) -> bool {
        matches!(
            self.state,
            State::Pending | State::Running { stop_asked: false }
        )
    }
}

/// How much a rule asks for at a look at everything.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AsksFor {
    Everything,
    /// It pauses: what the newest resource lacks of all that is due.
    One,
    /// It pauses, and one of its jobs is open.
    Nothing,
}

/// Every job the queue has, by its id.
#[derive(Debug, Default)]
pub struct Jobs {
    held: BTreeMap<JobId, HeldJob>,
}

impl Jobs {
    pub fn get(&self, id: &JobId) -> Option<&HeldJob> {
        self.held.get(id)
    }

    /// Hold `job`, unless the copy held is as late. Whether it was taken.
    pub fn take(&mut self, job: HeldJob) -> bool {
        let is_later = self
            .held
            .get(&job.id)
            .is_none_or(|held| held.revision < job.revision);
        if is_later {
            self.held.insert(job.id.clone(), job);
        }
        is_later
    }

    /// Let go of a job the queue has no longer. Whether it was held.
    pub fn let_go_of(&mut self, id: &JobId) -> bool {
        self.held.remove(id).is_some()
    }

    /// How much `rule` asks for, where it pauses after `pause_after_count`
    /// failures in a row. It pauses while the last of its jobs that ended, by
    /// when they ended, all failed for a passing reason. A job that was
    /// cancelled says nothing of either.
    pub fn asks_for(&self, rule: &str, pause_after_count: u64) -> AsksFor {
        let of_the_rule = || {
            self.held
                .values()
                .filter(|job| job.rule.as_deref() == Some(rule))
        };
        let mut ended: Vec<(Timestamp, bool)> = of_the_rule()
            .filter_map(|job| match &job.state {
                State::Ended {
                    how: End::Cancelled,
                    ..
                }
                | State::Pending
                | State::Running { .. } => None,
                State::Ended { at, how } => Some((*at, how.is_passing_failure())),
            })
            .collect();
        ended.sort_unstable_by_key(|(at, _)| std::cmp::Reverse(*at));
        let last = usize::try_from(pause_after_count).unwrap_or(usize::MAX);
        let is_paused = ended.len() >= last && ended[..last].iter().all(|(_, failed)| *failed);
        if !is_paused {
            AsksFor::Everything
        } else if of_the_rule().any(HeldJob::is_open) {
            AsksFor::Nothing
        } else {
            AsksFor::One
        }
    }
}
