//! What a request makes of the job it names (JOBS.md § `job:take`,
//! § `job:claim`, § `job:settle`, § `job:cancel-requested`), by how the job
//! stands. Nothing here asks the record or writes the queue: each answers with
//! the step `crate::line` is to take.

use crate::checkpoint::Checkpoint;
use crate::log::{Heard, How, Over};
use crate::record::yields_of;
use crate::room::has_room_for_result;
use crate::transitions as becomes;
use std::sync::LazyLock;
use xynolog::service_tables::dispatcher_messages;
use xynolog::types::{
    AssignedJobAppend, CancelAcceptedJobAppend, CancelledJobAppend, CompletedJobAppend,
    DispatcherMessagesErrorsItem, FailedJobAppend, FailedJobSettleCommand, FailureClass,
    Instrument, Job, JobAppendEvent, JobAssignedPayload, JobAttempt, JobCancelAcceptedPayload,
    JobCancelledPayload, JobCompletedPayload, JobError, JobFailed, JobFailedPayload, JobId,
    JobMade, JobPending, JobProgress, JobReleasedPayload, JobResult, JobRunning, JobSettleCommand,
    JobStopRequested, JobType, JobWorkerId, JobYield, ReleasedJobAppend, UserId,
};
use xynolog_core::jobs::{metadata_of, params_of};

/// A job, and what the log says that its own record does not.
#[derive(Debug, Clone)]
pub struct Stood {
    pub job: Job,
    /// What was made for it so far.
    pub made: Option<JobMade>,
    /// What the log says of it, where that was asked for.
    pub log: Option<Heard>,
}

/// What is to be done.
#[derive(Debug, Clone, PartialEq)]
pub enum Step {
    /// Nothing changes, and what is asked for is so already, or is not to be.
    Answer { accepted: bool },
    /// It is so by the queue, which is asked of the log before it is said: the
    /// dispatcher may have stopped between the two.
    IfItStands,
    /// The queue does not say, and the log does: this is decided again by it.
    ByTheLog,
    /// This becomes of the job, once the log has the event.
    Becomes(Box<Becoming>),
    /// The job cannot be completed with this result, for this reason.
    Refuse(Unfit),
}

/// Why a result is none that the job can have.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unfit {
    /// It is one of another kind of job.
    OfAnother,
    /// The job has no room for it.
    TooLarge,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Becoming {
    pub event: JobAppendEvent,
    pub job: Job,
}

fn step(event: impl Into<JobAppendEvent>, job: impl Into<Job>) -> Step {
    Step::Becomes(Box::new(Becoming {
        event: event.into(),
        job: job.into(),
    }))
}

const NOT_SO: Step = Step::Answer { accepted: false };
const SO_ALREADY: Step = Step::Answer { accepted: true };

type Instruments = Option<Vec<Instrument>>;

/// `by` takes the job by its id, which they saw with `last_attempt` over.
pub fn taken(stood: &Stood, by: &UserId, last_attempt: u64, instrument: &Instruments) -> Step {
    match &stood.job {
        Job::JobRunning(job) if job.holder == *by => Step::IfItStands,
        Job::JobPending(job) if may_have(job, by) && over(job) == last_attempt => {
            assign(stood, job, by, None, instrument)
        }
        _ => NOT_SO,
    }
}

/// `worker` of `by`'s claims, and has this job.
pub fn given_again(stood: &Stood, by: &UserId, worker: &JobWorkerId) -> Step {
    match &stood.job {
        Job::JobRunning(job) if job.holder == *by && job.worker.as_ref() == Some(worker) => {
            Step::IfItStands
        }
        _ => NOT_SO,
    }
}

/// `worker` of `by`'s claims, and this is the job whose turn it is. The worker
/// has it already where that was written, and the word of it came late.
pub fn claimed(stood: &Stood, by: &UserId, worker: &JobWorkerId, instrument: &Instruments) -> Step {
    match &stood.job {
        Job::JobRunning(_) => given_again(stood, by, worker),
        Job::JobPending(job) if may_have(job, by) => {
            assign(stood, job, by, Some(worker.clone()), instrument)
        }
        _ => NOT_SO,
    }
}

/// Whether the job was asked of `by`, or of nobody by name.
fn may_have(job: &JobPending, by: &UserId) -> bool {
    job.metadata.asked_of.as_ref().is_none_or(|name| name == by)
}

/// The last attempt at a job that waits, which is over; 0 for none.
fn over(job: &JobPending) -> u64 {
    job.last_attempt.as_ref().map_or(0, |last| last.attempt.0)
}

fn assign(
    stood: &Stood,
    job: &JobPending,
    by: &UserId,
    worker: Option<JobWorkerId>,
    instrument: &Instruments,
) -> Step {
    let logged = stood.log.as_ref().map_or(0, Heard::last_attempt);
    let attempt = JobAttempt(logged.max(over(job)) + 1);
    let metadata = &job.metadata;
    let event = JobAssignedPayload {
        yields: yields_of(&job.params),
        annotation_id: job.params.annotation_id.clone(),
        instrument: instrument.clone(),
        rule: metadata.rule,
        asked_of: metadata.asked_of.clone(),
        ..JobAssignedPayload::new(
            metadata.id.clone(),
            metadata.r#type,
            attempt,
            by.clone(),
            metadata.user_id.clone(),
        )
    };
    step(
        AssignedJobAppend::new(event),
        becomes::assigned(job, attempt, by.clone(), worker),
    )
}

/// The end `command` says of the attempt that `by` holds. `progress` is what
/// they reported that is not recorded yet.
pub fn settled(
    stood: &Stood,
    by: &UserId,
    command: &JobSettleCommand,
    progress: Option<&JobProgress>,
) -> Step {
    let attempt = attempt_of(command);
    let Job::JobRunning(held) = &stood.job else {
        return ended_so(stood, by, attempt, command);
    };
    if held.holder != *by || held.attempt != attempt {
        return ended_so(stood, by, attempt, command);
    }
    let held = progress.map_or_else(
        || held.clone(),
        |progress| becomes::progressed(held, progress),
    );
    match command {
        JobSettleCommand::CompletedJobSettleCommand(done) => {
            if let Some(result) = &done.result {
                if !is_of(result, &held) {
                    return Step::Refuse(Unfit::OfAnother);
                }
                if !has_room_for_result(&held, result) {
                    return Step::Refuse(Unfit::TooLarge);
                }
            }
            let event = JobCompletedPayload {
                yields: yields_of(&held.params),
                annotation_id: held.params.annotation_id.clone(),
                instrument: done.instrument.clone(),
                result: done.result.clone(),
                ..JobCompletedPayload::new(
                    held.metadata.id.clone(),
                    held.metadata.r#type,
                    held.attempt,
                    held.holder.clone(),
                )
            };
            step(
                CompletedJobAppend::new(event),
                becomes::completed(&held, done.result.clone()),
            )
        }
        JobSettleCommand::FailedJobSettleCommand(failed) => {
            let held = becomes::checkpointed(&held, &checkpoint_of_a_failure(failed));
            let will_retry = becomes::is_tried_again(
                &held.metadata,
                failed.failure_class,
                held.cancel_requested.is_some(),
                becomes::is_resource(stood.made.as_ref()),
            );
            fail(
                &held,
                failed.error.clone(),
                failed.failure_class,
                will_retry,
                &failed.instrument,
            )
        }
        JobSettleCommand::ReleasedJobSettleCommand(released) => {
            let checkpoint = Checkpoint {
                completed_units: released.completed_units.clone().unwrap_or_default(),
                unit_cursors: released.unit_cursors.clone(),
            };
            let held = becomes::checkpointed(&held, &checkpoint);
            let instrument = &released.instrument;
            if let Some(stop) = &held.cancel_requested {
                cancel_held(&held, stop, instrument)
            } else if becomes::is_resource(stood.made.as_ref()) {
                let row = given_back_once_made();
                let error = JobError(row.error.clone());
                fail(&held, error, Some(row.failure_class), false, instrument)
            } else {
                give_back(&held, instrument)
            }
        }
    }
}

pub fn named_by(command: &JobSettleCommand) -> &JobId {
    match command {
        JobSettleCommand::CompletedJobSettleCommand(done) => &done.job_id,
        JobSettleCommand::FailedJobSettleCommand(failed) => &failed.job_id,
        JobSettleCommand::ReleasedJobSettleCommand(released) => &released.job_id,
    }
}

pub fn attempt_of(command: &JobSettleCommand) -> JobAttempt {
    match command {
        JobSettleCommand::CompletedJobSettleCommand(done) => done.attempt,
        JobSettleCommand::FailedJobSettleCommand(failed) => failed.attempt,
        JobSettleCommand::ReleasedJobSettleCommand(released) => released.attempt,
    }
}

fn checkpoint_of_a_failure(failed: &FailedJobSettleCommand) -> Checkpoint {
    Checkpoint {
        completed_units: failed.completed_units.clone().unwrap_or_default(),
        unit_cursors: failed.unit_cursors.clone(),
    }
}

/// Whether the result is one of the job's kind: a decline is of any.
fn is_of(result: &JobResult, job: &JobRunning) -> bool {
    let (job_type, yields) = (job.metadata.r#type, yields_of(&job.params));
    match result {
        JobResult::MarkJobDone(_) => job_type == JobType::Mark,
        JobResult::YieldJobDone(_) => yields == Some(JobYield::Resource),
        JobResult::AnchoredTextJobDone(_) => yields == Some(JobYield::AnchoredText),
        JobResult::JobDeclined(_) => true,
    }
}

/// Whether the attempt is over as `command` says, by what the job tells of its
/// attempts. Of the last that is over it says whose it was and how it ended,
/// but for one that was cancelled as it waited: the log has that. Of one before
/// that it says that somebody had it, who failed or let go of it, since the job
/// went on.
fn ended_so(stood: &Stood, by: &UserId, attempt: JobAttempt, command: &JobSettleCommand) -> Step {
    let how = match command {
        JobSettleCommand::CompletedJobSettleCommand(_) => How::Done,
        JobSettleCommand::FailedJobSettleCommand(_) => How::Failed,
        JobSettleCommand::ReleasedJobSettleCommand(_) => How::LetGo,
    };
    let last = match (&stood.job, &stood.log) {
        (Job::JobCancelled(job), None) if job.attempt.is_none() => return Step::ByTheLog,
        (Job::JobCancelled(job), Some(log)) if job.attempt.is_none() => log.last_that_is_over(),
        (job, _) => last_over(job),
    };
    let accepted = last.is_some_and(|last| {
        if attempt == last.attempt {
            last.holder == by && last.how == how
        } else {
            attempt < last.attempt && how != How::Done
        }
    });
    Step::Answer { accepted }
}

/// The last attempt at the job that is over, where the job says so.
fn last_over(job: &Job) -> Option<Over<'_>> {
    let (attempt, holder, how) = match job {
        Job::JobComplete(job) => (job.attempt, &job.holder, How::Done),
        Job::JobFailed(job) => {
            let was_let_go = was_given_back_once_made(job);
            let how = if was_let_go { How::LetGo } else { How::Failed };
            (job.attempt?, job.holder.as_ref()?, how)
        }
        Job::JobCancelled(job) => (job.attempt?, job.holder.as_ref()?, How::LetGo),
        Job::JobPending(JobPending { last_attempt, .. })
        | Job::JobRunning(JobRunning { last_attempt, .. }) => {
            let last = last_attempt.as_ref()?;
            let has_failed = last.error.is_some();
            let how = if has_failed { How::Failed } else { How::LetGo };
            (last.attempt, &last.holder, how)
        }
    };
    Some(Over {
        attempt,
        holder,
        how,
    })
}

fn fail(
    held: &JobRunning,
    error: JobError,
    failure_class: Option<FailureClass>,
    will_retry: bool,
    instrument: &Instruments,
) -> Step {
    let event = FailedJobAppend::new(JobFailedPayload {
        yields: yields_of(&held.params),
        annotation_id: held.params.annotation_id.clone(),
        instrument: instrument.clone(),
        failure_class,
        ..JobFailedPayload::new(
            held.metadata.id.clone(),
            held.metadata.r#type,
            held.attempt,
            held.holder.clone(),
            error.0.clone(),
            will_retry,
        )
    });
    if will_retry {
        step(event, becomes::tried_again(held, error, failure_class))
    } else {
        step(event, becomes::failed(held, error, failure_class))
    }
}

fn give_back(held: &JobRunning, instrument: &Instruments) -> Step {
    let event = JobReleasedPayload {
        yields: yields_of(&held.params),
        annotation_id: held.params.annotation_id.clone(),
        instrument: instrument.clone(),
        ..JobReleasedPayload::new(
            held.metadata.id.clone(),
            held.metadata.r#type,
            held.attempt,
            held.holder.clone(),
        )
    };
    step(ReleasedJobAppend::new(event), becomes::given_back(held))
}

/// The cancellation of a job that `by` asked to be stopped, whose last attempt
/// and holder are the caller's to state where it had one.
fn cancellation(job: &Job, by: &UserId, instrument: &Instruments) -> JobCancelledPayload {
    let (metadata, params) = (metadata_of(job), params_of(job));
    JobCancelledPayload {
        yields: yields_of(params),
        annotation_id: params.annotation_id.clone(),
        instrument: instrument.clone(),
        rule: metadata.rule,
        asked_of: metadata.asked_of.clone(),
        ..JobCancelledPayload::new(
            metadata.id.clone(),
            metadata.r#type,
            metadata.user_id.clone(),
            by.clone(),
        )
    }
}

fn cancel_held(held: &JobRunning, stop: &JobStopRequested, instrument: &Instruments) -> Step {
    let event = JobCancelledPayload {
        attempt: Some(held.attempt),
        holder: Some(held.holder.clone()),
        ..cancellation(&held.clone().into(), &stop.by, instrument)
    };
    step(
        CancelledJobAppend::new(event),
        becomes::let_go(held, stop.clone()),
    )
}

/// `by` asks for the job to be stopped: cancelled where it waits, and where
/// somebody has it theirs to let go of.
pub fn stopped(stood: &Stood, by: &UserId, instrument: &Instruments) -> Step {
    match &stood.job {
        Job::JobPending(job) => step(
            CancelledJobAppend::new(cancellation(&stood.job, by, instrument)),
            becomes::cancelled(job, by.clone()),
        ),
        Job::JobRunning(job) if job.cancel_requested.is_none() => {
            let event = JobCancelAcceptedPayload {
                yields: yields_of(&job.params),
                annotation_id: job.params.annotation_id.clone(),
                instrument: instrument.clone(),
                ..JobCancelAcceptedPayload::new(
                    job.metadata.id.clone(),
                    job.metadata.r#type,
                    job.attempt,
                    job.holder.clone(),
                    by.clone(),
                )
            };
            step(
                CancelAcceptedJobAppend::new(event),
                becomes::stop_asked(job, by.clone()),
            )
        }
        Job::JobRunning(_) | Job::JobCancelled(_) => SO_ALREADY,
        Job::JobComplete(_) | Job::JobFailed(_) => NOT_SO,
    }
}

/// Whether the job's holder gave it back once its resource was made, by all
/// that is said of one that was.
fn was_given_back_once_made(job: &JobFailed) -> bool {
    let row = given_back_once_made();
    job.error.0 == row.error
        && job.failure_class == Some(row.failure_class)
        && becomes::is_resource(job.made.as_ref())
}

/// What is said of a job given back once its resource was made, and what kind
/// of failure that is.
fn given_back_once_made() -> &'static DispatcherMessagesErrorsItem {
    static ROW: LazyLock<DispatcherMessagesErrorsItem> = LazyLock::new(|| {
        dispatcher_messages()
            .expect("the SDK holds the table of the dispatcher's words")
            .errors
            .into_iter()
            .find(|row| row.name == "given-back-once-made")
            .expect("the table has a row for a job given back once made")
    });
    &ROW
}
