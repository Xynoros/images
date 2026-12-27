//! Whose turn it is: which of the pending jobs may be given out, and in what
//! order (JOBS.md § What a claim passes over, § In what order), and which of
//! them workers are woken for.
//!
//! Every job the queue holds is known here by what its turn goes by, as the
//! queue last read or wrote it. So a claim walks the jobs in order and reads
//! only the one it takes, however many wait.

use crate::admission::wake_up;
use crate::record::{metadata_of, params_of, text_asked_for};
use serde_json::json;
use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::mem::{Discriminant, discriminant};
use xynolog::types::{
    DerivedTextMediaType, Job, JobId, JobQueuedEvent, JobType, MarkJobParams, ResourceId,
    YieldJobRequest,
};

/// How a job stands, as far as a turn goes by it.
#[derive(Debug, Clone, PartialEq)]
enum Stands {
    /// Pending, and what workers are woken for it with; nothing for one whose
    /// parameters are not its type's, which nobody is ever given.
    Waiting(Option<Box<JobQueuedEvent>>),
    Running {
        stop_asked: bool,
    },
    Ended,
}

/// What a job is to a resource's text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Part {
    /// It makes the text that others wait for.
    Makes,
    /// It annotates the resource, and waits for the text.
    Needs,
    Neither,
}

/// A job, by what its turn goes by.
#[derive(Debug, Clone)]
struct Known {
    revision: u64,
    resource_id: ResourceId,
    created: String,
    is_by_rule: bool,
    part: Part,
    stands: Stands,
}

impl Known {
    fn of(job: &Job) -> Known {
        let (metadata, params) = (metadata_of(job), params_of(job));
        Known {
            revision: metadata.revision,
            resource_id: params.resource_id.clone(),
            created: metadata.created.clone(),
            is_by_rule: metadata.rule.is_some(),
            part: match metadata.r#type {
                JobType::Mark => Part::Needs,
                // One that takes the place of a text is waited for by none:
                // the resource has a text while the next is made.
                JobType::Yield => match text_asked_for(params) {
                    Some(text) if text.replaces.is_none() => Part::Makes,
                    Some(_) | None => Part::Neither,
                },
            },
            stands: match job {
                Job::JobPending(job) => {
                    Stands::Waiting(match wake_up(&job.metadata, &job.params) {
                        Ok(queued) => Some(Box::new(queued)),
                        Err(error) => {
                            xynolog_logging::error(
                                "A job whose parameters are not its type's",
                                json!({ "component": "job-queue", "jobId": job.metadata.id, "error": error.to_string() }),
                            );
                            None
                        }
                    })
                }
                Job::JobRunning(job) => Stands::Running {
                    stop_asked: job.cancel_requested_by.is_some(),
                },
                Job::JobComplete(_) | Job::JobFailed(_) | Job::JobCancelled(_) => Stands::Ended,
            },
        }
    }

    /// Whether it may still do what it is for.
    fn is_open(&self) -> bool {
        matches!(
            self.stands,
            Stands::Waiting(_) | Stands::Running { stop_asked: false }
        )
    }

    /// What workers are woken for it with, while it is pending.
    fn queued(&self) -> Option<&JobQueuedEvent> {
        match &self.stands {
            Stands::Waiting(queued) => queued.as_deref(),
            Stands::Running { .. } | Stands::Ended => None,
        }
    }

    fn place<'a>(&'a self, id: &'a JobId) -> Place<'a> {
        Place {
            is_by_rule: self.is_by_rule,
            created: &self.created,
            id,
        }
    }
}

/// Where a job stands among those that wait: what people asked for before
/// what rules did, the first asked for first of the one, and last of the
/// other.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Place<'a> {
    is_by_rule: bool,
    created: &'a str,
    id: &'a JobId,
}

impl Ord for Place<'_> {
    fn cmp(&self, other: &Self) -> Ordering {
        let by_when = if self.is_by_rule {
            other.created.cmp(self.created)
        } else {
            self.created.cmp(other.created)
        };
        self.is_by_rule
            .cmp(&other.is_by_rule)
            .then(by_when)
            .then_with(|| self.id.cmp(other.id))
    }
}

impl PartialOrd for Place<'_> {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// Every job the queue holds.
#[derive(Debug, Default)]
pub struct Turns {
    jobs: HashMap<JobId, Known>,
    of_resource: HashMap<ResourceId, HashSet<JobId>>,
}

impl Turns {
    /// Know `job` as it stands, unless it is known as late. What workers are
    /// to be woken for: each job that waited for this one, and does no more.
    pub fn take(&mut self, job: &Job) -> Vec<JobQueuedEvent> {
        let id = &metadata_of(job).id;
        let is_known = |known: &Known| known.revision >= metadata_of(job).revision;
        if self.jobs.get(id).is_some_and(is_known) {
            return Vec::new();
        }
        let known = Known::of(job);
        let resource_id = known.resource_id.clone();
        let waited: Vec<JobId> = match known.part {
            Part::Makes => self.waiting_on(&resource_id).cloned().collect(),
            Part::Needs | Part::Neither => Vec::new(),
        };
        self.jobs.insert(id.clone(), known);
        self.of_resource
            .entry(resource_id)
            .or_default()
            .insert(id.clone());
        waited
            .iter()
            .filter(|id| !self.waits(id))
            .filter_map(|id| self.jobs[id].queued().cloned())
            .collect()
    }

    /// The queue has the job no longer.
    pub fn forget(&mut self, id: &JobId) {
        let Some(known) = self.jobs.remove(id) else {
            return;
        };
        if let Some(ids) = self.of_resource.get_mut(&known.resource_id) {
            ids.remove(id);
            if ids.is_empty() {
                self.of_resource.remove(&known.resource_id);
            }
        }
    }

    /// The jobs about a resource.
    fn about(&self, resource_id: &ResourceId) -> impl Iterator<Item = (&JobId, &Known)> {
        self.of_resource
            .get(resource_id)
            .into_iter()
            .flatten()
            .map(|id| (id, &self.jobs[id]))
    }

    /// The job for the resource's text that others wait for, if any: of those
    /// that make it, the one asked for last, while it is open.
    fn text_waited_for(&self, resource_id: &ResourceId) -> Option<&JobId> {
        self.about(resource_id)
            .filter(|(_, known)| known.part == Part::Makes)
            .max_by_key(|(id, known)| (&known.created, *id))
            .filter(|(_, known)| known.is_open())
            .map(|(id, _)| id)
    }

    /// The pending jobs about a resource that wait for its text.
    fn waiting_on(&self, resource_id: &ResourceId) -> impl Iterator<Item = &JobId> {
        self.text_waited_for(resource_id)
            .into_iter()
            .flat_map(|_| self.about(resource_id))
            .filter(|(_, known)| known.part == Part::Needs && known.queued().is_some())
            .map(|(id, _)| id)
    }

    /// Whether the job is pending, and waits for its resource's text.
    pub fn waits(&self, id: &JobId) -> bool {
        self.jobs.get(id).is_some_and(|known| {
            known.part == Part::Needs
                && known.queued().is_some()
                && self.text_waited_for(&known.resource_id).is_some()
        })
    }

    /// What workers are woken for the job with, where it is pending and may be
    /// given out.
    pub fn offered(&self, id: &JobId) -> Option<&JobQueuedEvent> {
        let queued = self.jobs.get(id)?.queued()?;
        (!self.waits(id)).then_some(queued)
    }

    /// The pending jobs that may be given out, each by what workers are woken
    /// for it with, in the order they are. A text that others wait for has
    /// the place of the first of them, where that is before its own.
    pub fn in_order(&self) -> Vec<&JobQueuedEvent> {
        let mut turns: Vec<(Place<'_>, &JobQueuedEvent)> = self
            .jobs
            .iter()
            .filter(|(id, _)| !self.waits(id))
            .filter_map(|(id, known)| Some((self.turn_of(id, known), known.queued()?)))
            .collect();
        turns.sort_unstable_by_key(|(place, _)| *place);
        turns.into_iter().map(|(_, queued)| queued).collect()
    }

    /// Where a job that waits for none stands.
    fn turn_of<'a>(&'a self, id: &'a JobId, known: &'a Known) -> Place<'a> {
        let own = known.place(id);
        if known.part != Part::Makes || self.text_waited_for(&known.resource_id) != Some(id) {
            return own;
        }
        self.waiting_on(&known.resource_id)
            .map(|id| self.jobs[id].place(id))
            .fold(own, Ord::min)
    }

    /// Of each kind of job a claim can name, the one it would be given.
    pub fn first_of_each_kind(&self) -> Vec<&JobQueuedEvent> {
        let mut kinds = HashSet::new();
        self.in_order()
            .into_iter()
            .filter(|queued| kinds.insert(Kind::of(queued)))
            .collect()
    }

    /// Whether the queue goes by a job that ended: it made its resource's
    /// text, and one asked for before it is not over yet, which nobody is to
    /// wait for.
    pub fn is_gone_by(&self, id: &JobId) -> bool {
        self.jobs.get(id).is_some_and(|known| {
            let asked = (&known.created, id);
            known.part == Part::Makes
                && self.about(&known.resource_id).any(|(id, earlier)| {
                    earlier.part == Part::Makes
                        && earlier.stands != Stands::Ended
                        && (&earlier.created, id) < asked
                })
        })
    }
}

/// What a claim can name of a job.
#[derive(Debug, PartialEq, Eq, Hash)]
enum Kind {
    Mark(Discriminant<MarkJobParams>),
    Resource,
    Text(DerivedTextMediaType),
}

impl Kind {
    fn of(queued: &JobQueuedEvent) -> Kind {
        match queued {
            JobQueuedEvent::MarkJobQueuedEvent(mark) => Kind::Mark(discriminant(&mark.params)),
            JobQueuedEvent::YieldJobQueuedEvent(yielding) => match &yielding.params {
                YieldJobRequest::GenerationJobRequest(_) => Kind::Resource,
                YieldJobRequest::AnchoredTextJobParams(text) => Kind::Text(text.media_type),
            },
        }
    }
}
