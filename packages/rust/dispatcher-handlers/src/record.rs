//! A job's record as every state of it has one (JOBS.md § The job record),
//! how long a queue keeps it, and how a client is given it.

use crate::clock::age_of;
use serde::Deserialize;
use serde::de::value::MapDeserializer;
use std::time::Duration;
use xynolog::types::{
    AnchoredTextJobParams, Job, JobMetadata, JobParams, JobPosition, JobType, JobYield,
};

pub fn metadata_of(job: &Job) -> &JobMetadata {
    match job {
        Job::JobPending(j) => &j.metadata,
        Job::JobRunning(j) => &j.metadata,
        Job::JobComplete(j) => &j.metadata,
        Job::JobFailed(j) => &j.metadata,
        Job::JobCancelled(j) => &j.metadata,
    }
}

pub fn metadata_mut(job: &mut Job) -> &mut JobMetadata {
    match job {
        Job::JobPending(j) => &mut j.metadata,
        Job::JobRunning(j) => &mut j.metadata,
        Job::JobComplete(j) => &mut j.metadata,
        Job::JobFailed(j) => &mut j.metadata,
        Job::JobCancelled(j) => &mut j.metadata,
    }
}

pub fn params_of(job: &Job) -> &JobParams {
    match job {
        Job::JobPending(j) => &j.params,
        Job::JobRunning(j) => &j.params,
        Job::JobComplete(j) => &j.params,
        Job::JobFailed(j) => &j.params,
        Job::JobCancelled(j) => &j.params,
    }
}

/// What a `yield` job yields; nothing of any other.
pub fn yields_of(params: &JobParams) -> Option<JobYield> {
    let yields = params.rest.get("yields")?;
    JobYield::deserialize(yields).ok()
}

/// The text the job was asked to make, of the resource it is about; nothing
/// for a job that is asked for anything else.
pub fn text_asked_for(params: &JobParams) -> Option<AnchoredTextJobParams> {
    stated(params)
        .ok()
        .filter(|_| yields_of(params) == Some(JobYield::AnchoredText))
}

/// The parameters a job was created with, as `T` reads them: what the
/// caller sent, without whatever `T` does not name.
pub fn stated<'a, T: Deserialize<'a>>(params: &'a JobParams) -> Result<T, serde_json::Error> {
    T::deserialize(MapDeserializer::new(
        params
            .rest
            .iter()
            .map(|(name, value)| (name.as_str(), value)),
    ))
}

/// When the job ended, as its record says; nothing for one that has not.
pub fn ended_at(job: &Job) -> Option<&str> {
    match job {
        Job::JobPending(_) | Job::JobRunning(_) => None,
        Job::JobComplete(j) => Some(&j.completed_at),
        Job::JobFailed(j) => Some(&j.completed_at),
        Job::JobCancelled(j) => Some(&j.completed_at),
    }
}

/// Whether a queue that keeps an ended job for `retention` has this one: any
/// that has not ended, and one that ended no longer ago. One whose end is at
/// a time that cannot be read is kept no longer.
pub fn is_kept(job: &Job, retention: Duration) -> bool {
    ended_at(job).is_none_or(|ended| age_of(ended).is_some_and(|age| age <= retention))
}

/// The job's place in the order jobs are listed in: by when each was asked
/// for, and by id among equals.
pub fn place_of(job: &Job) -> JobPosition {
    let metadata = metadata_of(job);
    JobPosition {
        created: metadata.created.clone(),
        id: metadata.id.clone(),
    }
}

/// The job as its status is answered, as a list has it and as it is
/// announced: as the queue holds it, but that a `yield` job's parameters are
/// without their `context`.
/// That is what the job reads to make what it was asked to, which can be
/// large, and not what it was asked to make.
pub fn as_answered(mut job: Job) -> Job {
    let (metadata, params) = match &mut job {
        Job::JobPending(j) => (&j.metadata, &mut j.params),
        Job::JobRunning(j) => (&j.metadata, &mut j.params),
        Job::JobComplete(j) => (&j.metadata, &mut j.params),
        Job::JobFailed(j) => (&j.metadata, &mut j.params),
        Job::JobCancelled(j) => (&j.metadata, &mut j.params),
    };
    if metadata.r#type == JobType::Yield {
        params.rest.remove("context");
    }
    job
}
