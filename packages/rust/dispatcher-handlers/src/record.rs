//! A job's record as every state of it has one (JOBS.md § The job record),
//! and how long a queue keeps it.

use crate::clock::age_of;
use serde::Deserialize;
use std::time::Duration;
use xynolog::types::{Job, JobMetadata, JobParams, JobPosition, JobYield};
use xynolog_core::jobs::{ended_at, metadata_of};

pub fn metadata_mut(job: &mut Job) -> &mut JobMetadata {
    match job {
        Job::JobPending(j) => &mut j.metadata,
        Job::JobRunning(j) => &mut j.metadata,
        Job::JobComplete(j) => &mut j.metadata,
        Job::JobFailed(j) => &mut j.metadata,
        Job::JobCancelled(j) => &mut j.metadata,
    }
}

/// Which record of a job this is, where the later is the greater: of a job
/// that was made again under its id, once the one before was kept no longer,
/// each is later than any of that one. How often a job was written is counted
/// from its making.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Version {
    pub created: String,
    pub revision: u64,
}

impl Version {
    pub fn of(job: &Job) -> Version {
        let metadata = metadata_of(job);
        Version {
            created: metadata.created.clone(),
            revision: metadata.revision,
        }
    }
}

/// What a `yield` job yields; nothing of any other.
pub fn yields_of(params: &JobParams) -> Option<JobYield> {
    let yields = params.rest.get("yields")?;
    JobYield::deserialize(yields).ok()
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
