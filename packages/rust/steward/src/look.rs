//! What is done about what a resource lacks (STEWARD.md § What it does about
//! what is lacking).

use crate::jobs::{End, HeldJob, Jobs, State, Until};
use crate::rules::{Content, Rule};
use jiff::Timestamp;
use xynolog::types::JobId;

/// What the Steward does about one thing that is lacking.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Does {
    /// That job is waited for, and it looks again then.
    Waits { job: JobId, until: Until },
    /// It asks for that job, the rule's `number`th for the thing, and the one
    /// before it stands so.
    Asks {
        id: JobId,
        number: u64,
        before: Option<Stands>,
    },
    /// That job ended for a passing reason, and it is too soon to ask again.
    Later(JobId),
    /// It does not ask again. That job was the last.
    GivesUp(JobId),
}

/// What a resource's log tells of a job.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Told {
    pub job_id: JobId,
    /// Its place in the log.
    pub sequence: u64,
    pub what: What,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum What {
    /// Somebody has it.
    Assigned,
    /// Nobody has it any more, and it is to be done still.
    PutBack,
    Ended {
        at: Timestamp,
        how: End,
    },
}

/// How one of a rule's jobs stands, for the content it was asked for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Stands {
    Open,
    /// It completed, and is about another content: nobody has read this one.
    OfAnother,
    /// It ended then for a passing reason.
    Passing(Timestamp),
    /// It ended, and would end so again.
    Final,
    /// Somebody had it, and it was lost with the queue.
    Lost,
}

impl Stands {
    /// How it stands, for a line of the log to say.
    pub fn as_str(&self) -> &'static str {
        match self {
            Stands::Open => "open",
            Stands::OfAnother => "of-another-content",
            Stands::Passing(_) => "passing",
            Stands::Final => "final",
            Stands::Lost => "lost",
        }
    }

    /// How a job the queue has stands, for the content of `checksum`.
    pub fn held(job: &HeldJob, checksum: &str) -> Stands {
        match &job.state {
            State::Pending
            | State::Running {
                stop_asked: false, ..
            } => Stands::Open,
            // Somebody asked it to stop: it is as good as cancelled.
            State::Running {
                stop_asked: true, ..
            } => Stands::Final,
            State::Ended { at, how } => Stands::ended(*at, how, checksum),
        }
    }

    fn ended(at: Timestamp, how: &End, checksum: &str) -> Stands {
        match how {
            End::Completed {
                content_checksum: Some(about),
            } if about != checksum => Stands::OfAnother,
            End::Completed {
                content_checksum: Some(_),
            }
            | End::Cancelled => Stands::Final,
            // It completed and was of no content: the resource was gone from
            // under it, and may be back.
            End::Completed {
                content_checksum: None,
            } => Stands::Passing(at),
            End::Failed(_) if how.is_passing_failure() => Stands::Passing(at),
            End::Failed(_) => Stands::Final,
        }
    }

    /// How the job `id` stands by what the log tells; none where it tells
    /// nothing of it. The log's last word of it is what counts, and a job
    /// that was put back or given out, and is in no queue, is lost.
    pub fn told(told: &[Told], id: &JobId, checksum: &str) -> Option<Stands> {
        let last = told
            .iter()
            .filter(|told| told.job_id == *id)
            .max_by_key(|told| told.sequence)?;
        Some(match &last.what {
            What::Assigned | What::PutBack => Stands::Lost,
            What::Ended { at, how } => Stands::ended(*at, how, checksum),
        })
    }
}

/// The job that made a resource, and the content it made it with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Made {
    pub by: JobId,
    pub checksum: String,
}

impl Made {
    /// The wait for the job that made the resource, where the resource still
    /// holds what it made and it is open: a worker makes the text too.
    pub fn waited_for(&self, content: &Content, jobs: &Jobs) -> Option<Does> {
        let is_open = jobs.get(&self.by).is_some_and(HeldJob::is_open);
        (is_open && self.checksum == content.checksum).then(|| Does::Waits {
            job: self.by.clone(),
            until: Until::NotOpen,
        })
    }
}

/// What is done about a thing that is lacking, at `now`: the rule's own jobs
/// for it say, from the first number up. `id_of` is the id of the job of a
/// number, and `stands` how that job stands, or none where nothing is known
/// of it; what keeps it from saying is the answer.
pub fn does<E>(
    rule: &Rule,
    now: Timestamp,
    id_of: impl Fn(u64) -> JobId,
    mut stands: impl FnMut(&JobId) -> Result<Option<Stands>, E>,
) -> Result<Does, E> {
    let mut passing = 0;
    let mut number = 1;
    let mut before = None;
    loop {
        let id = id_of(number);
        let standing = stands(&id)?;
        match &standing {
            None => {
                return Ok(Does::Asks { id, number, before });
            }
            Some(Stands::Open) => {
                return Ok(Does::Waits {
                    job: id,
                    until: Until::Over,
                });
            }
            Some(Stands::Final) => return Ok(Does::GivesUp(id)),
            Some(Stands::Passing(at)) => {
                passing += 1;
                if passing >= rule.retry_count {
                    return Ok(Does::GivesUp(id));
                }
                if now.duration_since(*at) < rule.retry_every {
                    return Ok(Does::Later(id));
                }
            }
            Some(Stands::OfAnother | Stands::Lost) => {}
        }
        before = standing;
        number += 1;
    }
}
