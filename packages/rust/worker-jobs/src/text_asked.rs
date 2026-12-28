//! What the queue says of the text a resource does not have yet: whether a
//! worker is to make it, and how the last that tried ended (WORKER-SERVICE.md
//! N4). Which of a resource's jobs is waited for is the queue's rule, and one
//! function says it for both (`xynolog_core::jobs`).

use xynolog::client::XynologClient;
use xynolog::errors::XynologError;
use xynolog::job_description::job_description;
use xynolog::prelude::JobNamespace;
use xynolog::types::{Job, JobListRequest, ResourceId};
use xynolog_core::jobs::{MakesText, ended_at};

/// The most jobs the queue puts on a page.
const PAGE: u16 = 200;

pub(crate) struct TextAsked {
    /// Whether the queue has a job on the resource wait for its text.
    pub(crate) is_open: bool,
    /// The error of the job for the text that ended last, where that failed.
    pub(crate) failed: Option<String>,
}

impl TextAsked {
    /// Asks the queue for its jobs about `resource_id`: the open ones, and
    /// those that ended and that it still keeps.
    pub(crate) async fn of(
        client: &XynologClient,
        resource_id: &ResourceId,
    ) -> Result<TextAsked, XynologError> {
        let mut makers: Vec<(MakesText, Job)> = Vec::new();
        let mut page = JobListRequest {
            resource_id: Some(resource_id.clone()),
            ..JobListRequest::new(PAGE)
        };
        loop {
            let listed = client.job.list(page.clone()).await?;
            makers.extend(listed.jobs.into_iter().filter_map(|job| {
                // One whose parameters are not its type's makes nothing.
                let maker = MakesText::of(&job, &job_description(&job).ok()?)?;
                (maker.resource_id == *resource_id).then_some((maker, job))
            }));
            page.after = listed.next;
            if page.after.is_none() {
                break;
            }
        }
        let is_open = MakesText::waited_for(makers.iter().map(|(maker, _)| maker)).is_some();
        let ended = makers.into_iter().map(|(_, job)| job);
        let last = ended
            .filter(|job| ended_at(job).is_some())
            .max_by(|one, other| ended_at(one).cmp(&ended_at(other)));
        Ok(TextAsked {
            is_open,
            failed: match last {
                Some(Job::JobFailed(failed)) => Some(failed.error.0),
                Some(_) | None => None,
            },
        })
    }
}
