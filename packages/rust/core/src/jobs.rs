//! What a job says of itself, as every service reads it: what each has
//! whatever its status, and which job makes a resource's text, for which
//! others wait (JOBS.md § What a claim passes over).

use xynolog::job_description::JobRequest;
use xynolog::media_types::derives_text_of;
use xynolog::types::{Job, JobId, JobMetadata, JobParams, ResourceId, YieldJobRequest};

use crate::ids::resource_of_job;

pub fn metadata_of(job: &Job) -> &JobMetadata {
    match job {
        Job::JobPending(j) => &j.metadata,
        Job::JobRunning(j) => &j.metadata,
        Job::JobComplete(j) => &j.metadata,
        Job::JobFailed(j) => &j.metadata,
        Job::JobCancelled(j) => &j.metadata,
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

/// When the job ended, as its record says; nothing for one that has not.
pub fn ended_at(job: &Job) -> Option<&str> {
    match job {
        Job::JobPending(_) | Job::JobRunning(_) => None,
        Job::JobComplete(j) => Some(&j.completed_at),
        Job::JobFailed(j) => Some(&j.completed_at),
        Job::JobCancelled(j) => Some(&j.completed_at),
    }
}

/// A job that makes the text of a resource, which others may wait for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MakesText {
    pub job_id: JobId,
    /// The resource whose text it is.
    pub resource_id: ResourceId,
    /// When it was asked for.
    pub created: String,
    /// Whether a worker is to make it, or is making it. A person who has the
    /// job may need days for it, and whoever was asked to stop may never end
    /// it.
    pub is_open: bool,
}

impl MakesText {
    /// What `job`, asked for as `asked`, is to a resource's text: nothing
    /// where it makes none.
    ///
    /// One that takes the place of a text is waited for by none: the resource
    /// has a text while the next is made. Nor is one asked of somebody by
    /// name, who may take days.
    pub fn of(job: &Job, asked: &JobRequest) -> Option<MakesText> {
        let metadata = metadata_of(job);
        let resource_id = match asked {
            JobRequest::Mark(_) => return None,
            JobRequest::Yield(_) if metadata.asked_of.is_some() => return None,
            JobRequest::Yield(YieldJobRequest::AnchoredTextJobParams(text)) => {
                if text.replaces.is_some() {
                    return None;
                }
                params_of(job).resource_id.clone()
            }
            JobRequest::Yield(YieldJobRequest::GenerationJobRequest(resource)) => {
                let format = resource.output_media_type?;
                if !derives_text_of(format.as_str()) {
                    return None;
                }
                resource_of_job(&metadata.id)
            }
        };
        Some(MakesText {
            job_id: metadata.id.clone(),
            resource_id,
            created: metadata.created.clone(),
            is_open: match job {
                Job::JobPending(_) => true,
                Job::JobRunning(job) => job.worker.is_some() && job.cancel_requested.is_none(),
                Job::JobComplete(_) | Job::JobFailed(_) | Job::JobCancelled(_) => false,
            },
        })
    }

    /// Of the jobs that make one text, the one that others wait for, if any:
    /// the one asked for last, while it is open.
    pub fn waited_for<'a>(
        makers: impl IntoIterator<Item = &'a MakesText>,
    ) -> Option<&'a MakesText> {
        makers
            .into_iter()
            .max_by_key(|maker| (&maker.created, &maker.job_id))
            .filter(|maker| maker.is_open)
    }
}
