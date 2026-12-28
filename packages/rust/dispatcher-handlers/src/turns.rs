//! Whose turn it is: which of the pending jobs an account's claim may be
//! given, and in what order (JOBS.md § What a claim passes over, § In what
//! order), and who holds what.
//!
//! Every job the queue holds is known here by what its turn goes by, as the
//! queue last read or wrote it. So a claim walks the jobs in order and reads
//! only the one it takes, however many wait.

use crate::record::Version;
use crate::room::room_for_progress;
use serde_json::{Value, json};
use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use xynolog::job_description::{JobRequest, job_description};
use xynolog::job_filter::job_matches_filter;
use xynolog::types::{Job, JobAttempt, JobFilter, JobHeld, JobId, JobWorkerId, ResourceId, UserId};
use xynolog_core::jobs::{MakesText, metadata_of, params_of};

/// Who has a job, and in which attempt at it.
#[derive(Debug, Clone, PartialEq)]
pub struct Holding {
    pub holder: UserId,
    pub attempt: JobAttempt,
    /// The worker that claimed it; none where its holder took it by its id.
    pub worker: Option<JobWorkerId>,
    /// How many bytes a report of its progress may be.
    pub room_for_progress: usize,
}

/// How many jobs the queue holds, by status. The terminal counts are of the
/// jobs retention has yet to delete, not totals.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Stats {
    pub pending: u64,
    pub running: u64,
    pub complete: u64,
    pub failed: u64,
    pub cancelled: u64,
}

/// How a job stands, as far as a turn goes by it.
#[derive(Debug, Clone, PartialEq)]
enum Stands {
    /// Pending, and what a claim's filters are matched against; nothing for
    /// one whose parameters are not its type's, which nobody is ever given.
    Waiting(Option<Value>),
    Running {
        by: Holding,
        stop_asked: bool,
    },
    Ended(Ending),
}

/// How a job ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Ending {
    Complete,
    Failed,
    Cancelled,
}

/// What a job is to a resource's text.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Part {
    /// It makes the text of a resource, which others wait for.
    Makes(MakesText),
    /// It annotates this resource, and waits for the text.
    Needs(ResourceId),
    Neither,
}

/// A job, by what its turn goes by.
#[derive(Debug, Clone)]
struct Known {
    version: Version,
    asked_of: Option<UserId>,
    is_by_rule: bool,
    part: Part,
    stands: Stands,
}

/// What `job` is to a resource's text, asked for as `asked`.
fn part_of(job: &Job, asked: &JobRequest) -> Part {
    match asked {
        JobRequest::Mark(_) => Part::Needs(params_of(job).resource_id.clone()),
        JobRequest::Yield(_) => MakesText::of(job, asked).map_or(Part::Neither, Part::Makes),
    }
}

impl Known {
    fn of(job: &Job) -> Known {
        let metadata = metadata_of(job);
        let asked = job_description(job)
            .inspect_err(|error| {
                xynolog_logging::error(
                    "A job whose parameters are not its type's",
                    json!({ "component": "job-queue", "jobId": metadata.id, "error": error }),
                );
            })
            .ok();
        Known {
            version: Version::of(job),
            asked_of: metadata.asked_of.clone(),
            is_by_rule: metadata.rule.is_some(),
            part: asked
                .as_ref()
                .map_or(Part::Neither, |asked| part_of(job, asked)),
            stands: match job {
                Job::JobPending(job) => {
                    Stands::Waiting(asked.map(
                        |_| json!({ "jobType": job.metadata.r#type, "params": job.params.rest }),
                    ))
                }
                Job::JobRunning(job) => Stands::Running {
                    by: Holding {
                        holder: job.holder.clone(),
                        attempt: job.attempt,
                        worker: job.worker.clone(),
                        room_for_progress: room_for_progress(asked.as_ref()),
                    },
                    stop_asked: job.cancel_requested.is_some(),
                },
                Job::JobComplete(_) => Stands::Ended(Ending::Complete),
                Job::JobFailed(_) => Stands::Ended(Ending::Failed),
                Job::JobCancelled(_) => Stands::Ended(Ending::Cancelled),
            },
        }
    }

    fn maker(&self) -> Option<&MakesText> {
        match &self.part {
            Part::Makes(maker) => Some(maker),
            Part::Needs(_) | Part::Neither => None,
        }
    }

    fn makes(&self) -> Option<&ResourceId> {
        self.maker().map(|maker| &maker.resource_id)
    }

    fn needs(&self) -> Option<&ResourceId> {
        match &self.part {
            Part::Needs(resource_id) => Some(resource_id),
            Part::Makes(_) | Part::Neither => None,
        }
    }

    /// What a claim's filters are matched against, while it is pending.
    fn waiting(&self) -> Option<&Value> {
        match &self.stands {
            Stands::Waiting(description) => description.as_ref(),
            Stands::Running { .. } | Stands::Ended(_) => None,
        }
    }

    fn is_asked_of_another(&self, claimant: &UserId) -> bool {
        self.asked_of.as_ref().is_some_and(|name| name != claimant)
    }

    /// Where it stands of its own, for `claimant`: one asked of somebody else
    /// as one asked of nobody.
    fn place<'a>(&'a self, id: &'a JobId, claimant: &UserId) -> Place<'a> {
        Place {
            asked: if self.asked_of.as_ref() == Some(claimant) {
                Asked::OfTheClaimant
            } else if self.is_by_rule {
                Asked::ByRule
            } else {
                Asked::ByPeople
            },
            created: &self.version.created,
            id,
        }
    }
}

/// How a job was asked for, as far as its place goes by it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Asked {
    OfTheClaimant,
    ByPeople,
    ByRule,
}

/// Where a job stands among those that wait: what was asked of the claimant
/// by name before what people asked for, and that before what rules did; the
/// first asked for first of the two, and last of the other.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Place<'a> {
    asked: Asked,
    created: &'a str,
    id: &'a JobId,
}

impl Ord for Place<'_> {
    fn cmp(&self, other: &Self) -> Ordering {
        let by_when = match self.asked {
            Asked::ByRule => other.created.cmp(self.created),
            Asked::OfTheClaimant | Asked::ByPeople => self.created.cmp(other.created),
        };
        self.asked
            .cmp(&other.asked)
            .then(by_when)
            .then_with(|| self.id.cmp(other.id))
    }
}

impl PartialOrd for Place<'_> {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// A job that waits, and may be given to a claim.
#[derive(Debug, Clone, PartialEq)]
pub struct Candidate {
    pub id: JobId,
    /// When it was asked for.
    pub created: String,
}

/// Every job the queue holds.
#[derive(Debug, Default)]
pub struct Turns {
    jobs: HashMap<JobId, Known>,
    /// Of each resource, the jobs that make its text or need it.
    about: HashMap<ResourceId, HashSet<JobId>>,
}

impl Turns {
    /// Know `job` as it stands, unless it is known as late. The jobs that
    /// waited for this one, and do no more.
    pub fn take(&mut self, job: &Job) -> Vec<JobId> {
        let id = &metadata_of(job).id;
        let is_known = |known: &Known| known.version >= Version::of(job);
        if self.jobs.get(id).is_some_and(is_known) {
            return Vec::new();
        }
        let known = Known::of(job);
        let (makes, needs) = (known.makes().cloned(), known.needs().cloned());
        let waited: Vec<JobId> = makes
            .iter()
            .flat_map(|resource_id| self.waiting_on(resource_id))
            .cloned()
            .collect();
        self.remove(id);
        self.jobs.insert(id.clone(), known);
        if let Some(resource_id) = makes.clone().or(needs) {
            self.about
                .entry(resource_id)
                .or_default()
                .insert(id.clone());
        }
        let wait_still =
            makes.is_some_and(|resource_id| self.text_waited_for(&resource_id).is_some());
        if wait_still { Vec::new() } else { waited }
    }

    /// How many jobs there are, by status.
    pub fn stats(&self) -> Stats {
        let mut stats = Stats::default();
        for known in self.jobs.values() {
            *match &known.stands {
                Stands::Waiting(_) => &mut stats.pending,
                Stands::Running { .. } => &mut stats.running,
                Stands::Ended(Ending::Complete) => &mut stats.complete,
                Stands::Ended(Ending::Failed) => &mut stats.failed,
                Stands::Ended(Ending::Cancelled) => &mut stats.cancelled,
            } += 1;
        }
        stats
    }

    /// Which record of the job is known.
    pub fn version_of(&self, id: &JobId) -> Option<Version> {
        self.jobs.get(id).map(|known| known.version.clone())
    }

    /// The queue has the job no longer, and `last` was its last record. One
    /// that was made again since is known still.
    pub fn forget(&mut self, id: &JobId, last: &Version) {
        if self
            .jobs
            .get(id)
            .is_some_and(|known| known.version <= *last)
        {
            self.remove(id);
        }
    }

    fn remove(&mut self, id: &JobId) {
        let Some(known) = self.jobs.remove(id) else {
            return;
        };
        if let Some(resource_id) = known.makes().or(known.needs())
            && let Some(ids) = self.about.get_mut(resource_id)
        {
            ids.remove(id);
            if ids.is_empty() {
                self.about.remove(resource_id);
            }
        }
    }

    /// The jobs that make a resource's text or need it.
    fn about(&self, resource_id: &ResourceId) -> impl Iterator<Item = (&JobId, &Known)> {
        self.about
            .get(resource_id)
            .into_iter()
            .flatten()
            .map(|id| (id, &self.jobs[id]))
    }

    /// The job for the resource's text that others wait for, if any.
    fn text_waited_for(&self, resource_id: &ResourceId) -> Option<&JobId> {
        let makers = self
            .about(resource_id)
            .filter_map(|(_, known)| known.maker());
        MakesText::waited_for(makers).map(|maker| &maker.job_id)
    }

    /// The pending jobs about a resource that wait for its text.
    fn waiting_on(&self, resource_id: &ResourceId) -> impl Iterator<Item = &JobId> {
        self.text_waited_for(resource_id)
            .into_iter()
            .flat_map(|_| self.about(resource_id))
            .filter(|(_, known)| known.needs().is_some() && known.waiting().is_some())
            .map(|(id, _)| id)
    }

    /// The job for its text that others wait for, of each resource that has
    /// one.
    fn texts_waited_for(&self) -> HashMap<&ResourceId, &JobId> {
        self.about
            .keys()
            .filter_map(|resource_id| Some((resource_id, self.text_waited_for(resource_id)?)))
            .collect()
    }

    /// The pending jobs that a claim of `claimant`'s may be given, of those
    /// that match any of `accepts`, in the order they are given out. A text
    /// that others wait for has the place of the first of them, where that is
    /// before its own.
    pub fn in_order(&self, claimant: &UserId, accepts: &[JobFilter]) -> Vec<Candidate> {
        let texts = self.texts_waited_for();
        let mut turns: Vec<(Place<'_>, &JobId, &Known)> = self
            .jobs
            .iter()
            .filter(|(_, known)| {
                known.waiting().is_some_and(|description| {
                    accepts
                        .iter()
                        .any(|filter| job_matches_filter(filter, description))
                }) && !known.is_asked_of_another(claimant)
                    && !known
                        .needs()
                        .is_some_and(|resource_id| texts.contains_key(resource_id))
            })
            .map(|(id, known)| {
                let is_waited_for = known
                    .makes()
                    .is_some_and(|resource_id| texts.get(resource_id) == Some(&id));
                let place = if is_waited_for {
                    self.place_of_a_text(id, known, claimant)
                } else {
                    known.place(id, claimant)
                };
                (place, id, known)
            })
            .collect();
        turns.sort_unstable_by_key(|(place, ..)| *place);
        turns
            .into_iter()
            .map(|(_, id, known)| Candidate {
                id: id.clone(),
                created: known.version.created.clone(),
            })
            .collect()
    }

    /// Where a job stands that makes a text others wait for.
    fn place_of_a_text<'a>(
        &'a self,
        id: &'a JobId,
        known: &'a Known,
        claimant: &UserId,
    ) -> Place<'a> {
        known
            .makes()
            .into_iter()
            .flat_map(|resource_id| self.waiting_on(resource_id))
            .map(|id| self.jobs[id].place(id, claimant))
            .fold(known.place(id, claimant), Ord::min)
    }

    /// Who has the job, while somebody has.
    pub fn holding(&self, id: &JobId) -> Option<&Holding> {
        match &self.jobs.get(id)?.stands {
            Stands::Running { by, .. } => Some(by),
            Stands::Waiting(_) | Stands::Ended(_) => None,
        }
    }

    /// Every job that one of the account's workers claimed and has, the first
    /// asked for first.
    pub fn held_by_workers_of(&self, account: &UserId) -> Vec<JobHeld> {
        let mut held: Vec<(&str, JobHeld)> = self
            .jobs
            .iter()
            .filter_map(|(id, known)| match &known.stands {
                Stands::Running {
                    by:
                        Holding {
                            holder,
                            attempt,
                            worker: Some(worker),
                            ..
                        },
                    ..
                } if holder == account => Some((
                    known.version.created.as_str(),
                    JobHeld {
                        job_id: id.clone(),
                        worker: worker.clone(),
                        attempt: *attempt,
                    },
                )),
                Stands::Running { .. } | Stands::Waiting(_) | Stands::Ended(_) => None,
            })
            .collect();
        held.sort_unstable_by(|(a, one), (b, other)| {
            a.cmp(b).then_with(|| one.job_id.cmp(&other.job_id))
        });
        held.into_iter().map(|(_, held)| held).collect()
    }

    /// Whether the queue goes by a job that ended: it made a resource's text,
    /// and one asked for before it is not over yet, which nobody is to wait
    /// for.
    pub fn is_gone_by(&self, id: &JobId) -> bool {
        self.jobs.get(id).is_some_and(|known| {
            let asked = (&known.version.created, id);
            known.makes().is_some_and(|resource_id| {
                self.about(resource_id).any(|(id, earlier)| {
                    earlier.makes().is_some()
                        && !matches!(earlier.stands, Stands::Ended(_))
                        && (&earlier.version.created, id) < asked
                })
            })
        })
    }
}
