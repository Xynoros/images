//! How a job stands by the log of its resource (JOBS.md § The record comes
//! first), as the Archivist answers a `job:append`: how many of the job's
//! events the log has, those of its last attempt, and what was made for it.

use crate::transitions as becomes;
use serde_json::json;
use xynolog::types::{
    Job, JobAppendEvent, JobAppendOkResponse, JobAttempt, JobError, JobMade, JobPending,
    JobRunning, JobStopRequested, StoredEventResponse, UserId,
};

/// What the log says of a job.
#[derive(Debug, Clone, PartialEq)]
pub struct Heard {
    /// How many of the job's events the log has, the making of its resource
    /// among them.
    pub count: u64,
    /// Those of its last attempt, the earliest first.
    pub events: Vec<JobAppendEvent>,
    /// What was made for the job.
    pub made: Option<JobMade>,
}

/// How an attempt ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum How {
    Done,
    Failed,
    /// Its holder let go of the job.
    LetGo,
}

/// An attempt that is over.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Over<'a> {
    pub attempt: JobAttempt,
    pub holder: &'a UserId,
    pub how: How,
}

/// An event of a job, whose making the Archivist adds, which is not the
/// dispatcher's to compare.
fn as_decided(mut event: JobAppendEvent) -> JobAppendEvent {
    match &mut event {
        JobAppendEvent::CompletedJobAppend(e) => e.payload.made = None,
        JobAppendEvent::FailedJobAppend(e) => e.payload.made = None,
        JobAppendEvent::CancelledJobAppend(e) => e.payload.made = None,
        JobAppendEvent::AssignedJobAppend(_)
        | JobAppendEvent::CancelAcceptedJobAppend(_)
        | JobAppendEvent::ReleasedJobAppend(_) => {}
    }
    event
}

impl Heard {
    /// The Archivist's answer, or why it is none.
    pub fn read(answer: JobAppendOkResponse) -> Result<Heard, serde_json::Error> {
        let of_a_job = |event: StoredEventResponse| {
            serde_json::from_value(json!({ "type": event.r#type, "payload": event.payload }))
        };
        Ok(Heard {
            count: answer.count,
            events: answer
                .events
                .into_iter()
                .map(of_a_job)
                .collect::<Result<_, _>>()?,
            made: answer.made,
        })
    }

    /// Whether the log has `event` as the one after the `after` that the
    /// dispatcher knew: the Archivist has appended it, now or when it was sent
    /// before and its answer was not heard.
    pub fn has(&self, event: &JobAppendEvent, after: u64) -> bool {
        self.count == after + 1
            && self
                .events
                .last()
                .is_some_and(|last| as_decided(last.clone()) == as_decided(event.clone()))
    }

    /// The last attempt the log has, and 0 for none.
    pub fn last_attempt(&self) -> u64 {
        self.events
            .iter()
            .filter_map(|event| match event {
                JobAppendEvent::AssignedJobAppend(e) => Some(e.payload.attempt.0),
                _ => None,
            })
            .max()
            .unwrap_or(0)
    }

    /// The last attempt that is over.
    pub fn last_that_is_over(&self) -> Option<Over<'_>> {
        self.events.iter().rev().find_map(attempt_ended)
    }

    /// The job as the log has it, where the queue has it otherwise.
    ///
    /// An assignment that the queue does not have was told to nobody, since
    /// whoever asked is answered after the queue has it: the job still waits.
    pub fn learned(&self, job: &Job) -> Option<Job> {
        let learned = match job {
            Job::JobRunning(running) => self.learned_of_one_held(running),
            Job::JobPending(pending) => self.learned_of_one_that_waits(pending),
            Job::JobComplete(_) | Job::JobFailed(_) | Job::JobCancelled(_) => None,
        }?;
        Some(becomes::with_made(learned, self.made.clone()))
    }

    /// Who the job's stop was asked for by, in the attempt the log has last.
    fn stop(&self) -> Option<UserId> {
        self.events.iter().find_map(|event| match event {
            JobAppendEvent::CancelAcceptedJobAppend(e) => {
                Some(e.payload.cancel_requested_by.clone())
            }
            _ => None,
        })
    }

    fn learned_of_one_held(&self, job: &JobRunning) -> Option<Job> {
        if self.last_attempt() > job.attempt.0 {
            // That one was over by then, and how is no longer told.
            let waits = becomes::given_back(job);
            return Some(
                self.learned_of_one_that_waits(&waits)
                    .unwrap_or(Job::JobPending(waits)),
            );
        }
        if self.last_attempt() < job.attempt.0 {
            return None;
        }
        let stopping = match (&job.cancel_requested, self.stop()) {
            (None, Some(by)) => becomes::stop_asked(job, by),
            (Some(_), _) | (None, None) => job.clone(),
        };
        match self.events.last().and_then(|last| ended(last, &stopping)) {
            Some(ended) => Some(ended),
            None => (stopping != *job).then_some(Job::JobRunning(stopping)),
        }
    }

    fn learned_of_one_that_waits(&self, job: &JobPending) -> Option<Job> {
        let last = self.events.last()?;
        // One that nobody had, or that was given back before it was cancelled.
        if let JobAppendEvent::CancelledJobAppend(e) = last
            && e.payload.attempt.is_none()
        {
            let by = e.payload.cancel_requested_by.clone();
            return Some(Job::JobCancelled(becomes::cancelled(job, by)));
        }
        // How the attempt ended that the queue has forgotten, or never had: one
        // the job names already is known.
        let Over {
            attempt, holder, ..
        } = attempt_ended(last)?;
        let known = job.last_attempt.as_ref().map_or(0, |last| last.attempt.0);
        if attempt.0 <= known {
            return None;
        }
        let held = becomes::assigned(job, attempt, holder.clone(), None);
        let held = match self.stop() {
            Some(by) => becomes::stop_asked(&held, by),
            None => held,
        };
        ended(last, &held)
    }
}

/// The attempt an event ends.
fn attempt_ended(event: &JobAppendEvent) -> Option<Over<'_>> {
    let (attempt, holder, how) = match event {
        JobAppendEvent::AssignedJobAppend(_) | JobAppendEvent::CancelAcceptedJobAppend(_) => {
            return None;
        }
        JobAppendEvent::ReleasedJobAppend(e) => (e.payload.attempt, &e.payload.holder, How::LetGo),
        JobAppendEvent::CompletedJobAppend(e) => (e.payload.attempt, &e.payload.holder, How::Done),
        JobAppendEvent::FailedJobAppend(e) => (e.payload.attempt, &e.payload.holder, How::Failed),
        JobAppendEvent::CancelledJobAppend(e) => {
            (e.payload.attempt?, e.payload.holder.as_ref()?, How::LetGo)
        }
    };
    Some(Over {
        attempt,
        holder,
        how,
    })
}

/// What `event` makes of the job somebody has, where it ends their attempt.
fn ended(event: &JobAppendEvent, job: &JobRunning) -> Option<Job> {
    Some(match event {
        JobAppendEvent::AssignedJobAppend(_) | JobAppendEvent::CancelAcceptedJobAppend(_) => {
            return None;
        }
        JobAppendEvent::ReleasedJobAppend(_) => Job::JobPending(becomes::given_back(job)),
        JobAppendEvent::CompletedJobAppend(e) => {
            Job::JobComplete(becomes::completed(job, e.payload.result.clone()))
        }
        JobAppendEvent::FailedJobAppend(e) => {
            let (error, class) = (JobError(e.payload.error.clone()), e.payload.failure_class);
            if e.payload.will_retry {
                Job::JobPending(becomes::tried_again(job, error, class))
            } else {
                Job::JobFailed(becomes::failed(job, error, class))
            }
        }
        JobAppendEvent::CancelledJobAppend(e) => {
            let stop = job
                .cancel_requested
                .clone()
                .unwrap_or_else(|| JobStopRequested {
                    by: e.payload.cancel_requested_by.clone(),
                    at: crate::clock::now(),
                });
            Job::JobCancelled(becomes::let_go(job, stop))
        }
    })
}
