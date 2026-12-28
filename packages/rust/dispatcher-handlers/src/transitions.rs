//! What each change makes of a job (JOBS.md § The state machine), whatever
//! queue holds it. None writes anything: which of them comes about is
//! `crate::decisions`', and that the record has it first is `crate::line`'s.
//! How many times the job has been written (`metadata.revision`) is the
//! queue's to count.

use crate::checkpoint::{self, Checkpoint};
use crate::clock::now;
use crate::room::{has_room_for_progress, units_of};
use xynolog::types::{
    FailureClass, Job, JobAttempt, JobCancelled, JobComplete, JobError, JobFailed, JobLastAttempt,
    JobMade, JobMetadata, JobPending, JobProgress, JobResult, JobRunning, JobStopRequested, JobStoredProgress,
    JobWorkerId, UserId,
};
use xynolog_core::jobs::{metadata_of, params_of};

/// Whether a job is tried again after an attempt of it failed, with a failure
/// of this class (JOBS.md § Retries): while budget is left, unless the same
/// request cannot succeed, a stop is asked for, or its resource is made,
/// which nobody could make again. Protocol's `jobs/retry-cases.json` holds it.
pub fn is_tried_again(
    metadata: &JobMetadata,
    failure_class: Option<FailureClass>,
    stop_asked: bool,
    resource_made: bool,
) -> bool {
    let may_pass = match failure_class {
        Some(FailureClass::Deterministic | FailureClass::Withheld) => false,
        Some(FailureClass::Transient) | None => true,
    };
    may_pass && metadata.retry_count < metadata.max_retries && !stop_asked && !resource_made
}

/// Whether what was made for a job is its resource.
pub fn is_resource(made: Option<&JobMade>) -> bool {
    matches!(made, Some(JobMade::ResourceMade(_)))
}

/// Somebody has the job, in this attempt at it: as `worker` where they claimed
/// it, and as none where they took it by its id.
pub fn assigned(
    job: &JobPending,
    attempt: JobAttempt,
    holder: UserId,
    worker: Option<JobWorkerId>,
) -> JobRunning {
    let now = now();
    JobRunning {
        worker,
        last_attempt: job.last_attempt.clone(),
        ..JobRunning::new(
            job.metadata.clone(),
            job.params.clone(),
            attempt,
            holder,
            now.clone(),
            JobStoredProgress::Empty(Default::default()),
            now,
        )
    }
}

/// How far the holder of the job says they are, in place of what they last
/// said, where the job has room for it.
pub fn progressed(job: &JobRunning, progress: &JobProgress) -> Option<JobRunning> {
    has_room_for_progress(job, progress).then(|| JobRunning {
        progress: JobStoredProgress::JobProgress(progress.clone()),
        heard_at: now(),
        ..job.clone()
    })
}

/// How much of the job is done, merged into what was.
pub fn checkpointed(job: &JobRunning, checkpoint: &Checkpoint) -> JobRunning {
    JobRunning {
        metadata: checkpoint::merged(&job.metadata, &units_of(&job.clone().into()), checkpoint),
        heard_at: now(),
        ..job.clone()
    }
}

/// `by` asks for the job to be stopped, which somebody has.
pub fn stop_asked(job: &JobRunning, by: UserId) -> JobRunning {
    JobRunning {
        cancel_requested: Some(JobStopRequested { by, at: now() }),
        ..job.clone()
    }
}

/// The work is done, by its holder's word.
pub fn completed(job: &JobRunning, result: Option<JobResult>) -> JobComplete {
    JobComplete {
        cancel_requested: job.cancel_requested.clone(),
        result,
        ..JobComplete::new(
            job.metadata.clone(),
            job.params.clone(),
            job.attempt,
            job.holder.clone(),
            job.started_at.clone(),
            job.progress.clone(),
            now(),
        )
    }
}

/// The attempt failed, and with it the job.
pub fn failed(job: &JobRunning, error: JobError, failure_class: Option<FailureClass>) -> JobFailed {
    JobFailed {
        attempt: Some(job.attempt),
        holder: Some(job.holder.clone()),
        started_at: Some(job.started_at.clone()),
        progress: Some(job.progress.clone()),
        cancel_requested: job.cancel_requested.clone(),
        failure_class,
        ..JobFailed::new(job.metadata.clone(), job.params.clone(), now(), error)
    }
}

/// The attempt failed, and the job waits to be tried again: one retry is
/// spent.
pub fn tried_again(
    job: &JobRunning,
    error: JobError,
    failure_class: Option<FailureClass>,
) -> JobPending {
    let waits = given_back(job);
    JobPending {
        metadata: JobMetadata {
            retry_count: job.metadata.retry_count + 1,
            ..waits.metadata
        },
        last_attempt: waits.last_attempt.map(|last| JobLastAttempt {
            error: Some(error),
            failure_class,
            ..last
        }),
        ..waits
    }
}

/// Its holder let go of the job, which waits for somebody again.
pub fn given_back(job: &JobRunning) -> JobPending {
    JobPending {
        last_attempt: Some(JobLastAttempt::new(job.attempt, job.holder.clone(), now())),
        ..JobPending::new(job.metadata.clone(), job.params.clone())
    }
}

/// Its holder let go of the job after a stop was asked for, by `stop`.
pub fn let_go(job: &JobRunning, stop: JobStopRequested) -> JobCancelled {
    JobCancelled {
        attempt: Some(job.attempt),
        holder: Some(job.holder.clone()),
        started_at: Some(job.started_at.clone()),
        progress: Some(job.progress.clone()),
        ..JobCancelled::new(job.metadata.clone(), job.params.clone(), now(), stop)
    }
}

/// `by` asks for a job to be stopped that nobody has.
pub fn cancelled(job: &JobPending, by: UserId) -> JobCancelled {
    let at = now();
    JobCancelled::new(
        job.metadata.clone(),
        job.params.clone(),
        at.clone(),
        JobStopRequested { by, at },
    )
}

/// The Archivist does not hold the job's resource, so no log can say what
/// becomes of the job, and it fails in the Archivist's words.
pub fn without_a_resource(job: &Job, error: JobError) -> JobFailed {
    match job {
        Job::JobRunning(job) => failed(job, error, None),
        Job::JobPending(_) | Job::JobComplete(_) | Job::JobFailed(_) | Job::JobCancelled(_) => {
            JobFailed::new(
                metadata_of(job).clone(),
                params_of(job).clone(),
                now(),
                error,
            )
        }
    }
}

/// An ended job, with what the record says was made for it. One that has not
/// ended says nothing of that.
pub fn with_made(job: Job, made: Option<JobMade>) -> Job {
    match job {
        Job::JobComplete(job) => Job::JobComplete(JobComplete { made, ..job }),
        Job::JobFailed(job) => Job::JobFailed(JobFailed { made, ..job }),
        Job::JobCancelled(job) => Job::JobCancelled(JobCancelled { made, ..job }),
        Job::JobPending(_) | Job::JobRunning(_) => job,
    }
}
