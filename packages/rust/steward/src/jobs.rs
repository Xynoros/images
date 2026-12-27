//! Every job the queue has, as far as the Steward goes by them (STEWARD.md
//! § When it looks), and how much a rule asks for by them (§ When a rule
//! pauses).

use jiff::Timestamp;
use std::collections::{BTreeMap, BTreeSet};
use xynolog::types::{FailureClass, Job, JobId, JobResult, JobType, ResourceId};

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

/// The content a job that completed is about, as its result names it.
pub fn content_of(result: &JobResult) -> Option<String> {
    match result {
        JobResult::AnchoredTextJobDone(done) => done.content_checksum.clone(),
        JobResult::JobDeclined(declined) => declined.content_checksum.clone(),
        JobResult::MarkJobDone(_) | JobResult::YieldJobDone(_) => None,
    }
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
    /// Somebody has it, and may have been asked to stop.
    Running {
        /// They took it by its id, and no worker of theirs claimed it.
        by_hand: bool,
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
    /// Whether it is asked of somebody by name.
    pub by_name: bool,
    pub state: State,
}

impl HeldJob {
    /// A job as the queue tells of it. Why it cannot be gone by, where it says
    /// that it ended at no time that can be read.
    pub fn of(job: &Job) -> Result<HeldJob, jiff::Error> {
        let ended = |at: &str, how| at.parse().map(|at| State::Ended { at, how });
        let (metadata, params, state) = match job {
            Job::JobPending(job) => (&job.metadata, &job.params, Ok(State::Pending)),
            Job::JobRunning(job) => {
                let state = State::Running {
                    by_hand: job.worker.is_none(),
                    stop_asked: job.cancel_requested.is_some(),
                };
                (&job.metadata, &job.params, Ok(state))
            }
            Job::JobComplete(job) => {
                let how = End::Completed {
                    content_checksum: job.result.as_ref().and_then(content_of),
                };
                (&job.metadata, &job.params, ended(&job.completed_at, how))
            }
            Job::JobFailed(job) => {
                let how = End::Failed(job.failure_class);
                (&job.metadata, &job.params, ended(&job.completed_at, how))
            }
            Job::JobCancelled(job) => {
                let how = End::Cancelled;
                (&job.metadata, &job.params, ended(&job.completed_at, how))
            }
        };
        Ok(HeldJob {
            id: metadata.id.clone(),
            revision: metadata.revision,
            resource_id: params.resource_id.clone(),
            rule: metadata.rule.map(|rule| rule.as_str().to_owned()),
            is_mark: metadata.r#type == JobType::Mark,
            by_name: metadata.asked_of.is_some(),
            state: state?,
        })
    }

    /// Whether somebody asked for it, and it is about to want its resource's
    /// text.
    fn wants_a_text(&self) -> bool {
        self.is_mark && self.rule.is_none() && self.state == State::Pending
    }

    /// Whether a worker has it or is to, and may still do what it is for: it
    /// is open as the queue takes it (JOBS.md § What a claim passes over).
    pub fn is_open(&self) -> bool {
        let by_hand = matches!(self.state, State::Running { by_hand: true, .. });
        self.is_going_on() && !by_hand && !self.by_name
    }

    /// Whether it may still be done, by whoever has it or will.
    pub fn is_going_on(&self) -> bool {
        match self.state {
            State::Pending => true,
            State::Running { stop_asked, .. } => !stop_asked,
            State::Ended { .. } => false,
        }
    }

    /// Whether what waits for it `until` then waits still.
    pub fn is_waited_for(&self, until: Until) -> bool {
        match until {
            Until::NotOpen => self.is_open(),
            Until::Over => self.is_going_on(),
        }
    }
}

/// Until when a job is waited for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Until {
    /// Until no worker has it or is to. What only a worker makes is waited for
    /// so.
    NotOpen,
    /// Until it ends or is asked to stop, whoever has it.
    Over,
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
    /// Of each resource, the jobs somebody asked for that want its text.
    wanting: BTreeMap<ResourceId, BTreeSet<JobId>>,
}

impl Jobs {
    pub fn get(&self, id: &JobId) -> Option<&HeldJob> {
        self.held.get(id)
    }

    pub fn ids(&self) -> impl Iterator<Item = &JobId> {
        self.held.keys()
    }

    /// Hold `job`, unless the copy held is as late. Whether it was taken.
    pub fn take(&mut self, job: HeldJob) -> bool {
        let is_later = self
            .held
            .get(&job.id)
            .is_none_or(|held| held.revision < job.revision);
        if is_later {
            self.let_go_of(&job.id);
            if job.wants_a_text() {
                self.wanting
                    .entry(job.resource_id.clone())
                    .or_default()
                    .insert(job.id.clone());
            }
            self.held.insert(job.id.clone(), job);
        }
        is_later
    }

    /// Let go of a job the queue has no longer. Whether it was held.
    pub fn let_go_of(&mut self, id: &JobId) -> bool {
        let Some(job) = self.held.remove(id) else {
            return false;
        };
        if let Some(wanting) = self.wanting.get_mut(&job.resource_id) {
            wanting.remove(id);
            if wanting.is_empty() {
                self.wanting.remove(&job.resource_id);
            }
        }
        true
    }

    /// Whether a job somebody asked for is pending on the resource, and wants
    /// its text.
    pub fn is_wanted(&self, resource_id: &ResourceId) -> bool {
        self.wanting.contains_key(resource_id)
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
