//! One held job, from the claim that handed it over to the end of its attempt.
//!
//! The SDK's claiming is the worker's side of the queue: a held job says its
//! own lifecycle and ends once (WORKER-CONTRACT.md). What is done of it is
//! `xynolog_worker_jobs`'. This does it, and says how it went: completed, with
//! its result; released, with the units it finished, where it was asked to stop
//! or is to wait; or failed, with the failure's class and where the job stood.
//!
//! What interrupts the engine meanwhile ends the work where it stands. Trouble
//! fails the job. A service that stops has its claims give the job back, but
//! for one that has sent what it made: that one is done, and is waited for.
//! Nothing interrupts the saying of an end. Work that is done is said to be
//! done, where an end given up would have the queue hand the job out again.

use std::convert::Infallible;
use std::pin::pin;

use serde_json::json;
use tokio::sync::watch;
use xynolog::claims::{Held, HeldJob, HeldMarkJob, HeldYieldJob};
use xynolog::errors::XynologError;
use xynolog::service_texts::{
    worker_messages_errors_not_served, worker_messages_job_mark, worker_messages_job_yield,
};
use xynolog::trace::continuing;
use xynolog::transport::BoxFuture;
use xynolog::types::{
    Instrument, Job, JobFailure, JobId, JobReached, JobReply, MarkJobResult, YieldJobParams,
    YieldJobResult,
};
use xynolog_inference::client::InferenceClient;
use xynolog_worker_jobs::failure::{DeterministicJobError, WorkEnded, WorkError};
use xynolog_worker_jobs::generation::generate;
use xynolog_worker_jobs::mark::{mark, motivation_of};
use xynolog_worker_jobs::text::give_text;
use xynolog_worker_jobs::work::{AtWork, Ended, Stood, yields_of};

use crate::engine::{DoesWith, There};
use crate::interruptions::{Interruption, Interruptions};
use crate::said;
use crate::telemetry::{JobOutcome, NamedJob};

/// The work of a job, which ends in what it completes with.
///
/// A future given to an async function is kept in its own twice over, and the
/// work goes through several: held by its address, it does not fill the stack
/// of the thread that does it.
type Work<'a, Done> = BoxFuture<'a, Result<Ended<Done>, WorkError>>;

/// Do `job` `there`, `with` what its engine does its jobs with, and say how
/// its attempt ended.
///
/// A failure of the work is the job's, and is not answered here. What
/// `interruptions` come is for the engine to ask of them.
pub(crate) async fn hold<Model: InferenceClient>(
    there: &There,
    with: &DoesWith<Model>,
    job: HeldJob,
    interruptions: &mut Interruptions<'_>,
) {
    let record = job.record();
    let job_id = record.job_id.clone();
    xynolog_logging::info(
        "Processing job",
        json!({ "jobId": job_id, "type": record.job_type, "resourceId": record.resource_id }),
    );
    let named = NamedJob::of(&there.kb, &job);
    let instrument = with.instrument(&job);
    let counting = named.counting();
    let trace = job.trace().clone();
    let stood = Stood::of(record);
    let stopping = interruptions.stopping;
    let mut holding = Holding {
        interruptions,
        job_id: &job_id,
        instrument: &instrument,
        stood: &stood,
    };
    // Held by its address, for the reason `Work` is.
    let held = Box::pin(async {
        let at = match with {
            DoesWith::Model { model, .. } => Some(AtWork {
                client: &there.client,
                kb: &there.kb,
                model: &**model,
                instrument: &instrument,
                stopping,
            }),
            DoesWith::Programs(_) => None,
        };
        match job {
            HeldJob::Mark(job) => {
                let called = worker_messages_job_mark(motivation_of(job.description()));
                let work: Work<'_, MarkJobResult> = match &at {
                    Some(at) => Box::pin(mark(at, &job, &stood)),
                    None => not_served(&called),
                };
                let worked = holding.worked(&job, &called, work).await;
                holding.ended(job, worked, HeldMarkJob::complete).await
            }
            HeldJob::Yield(job) => {
                let called = worker_messages_job_yield(yields_of(job.description()));
                let (compiler, readers) = (&there.compiler, &*there.readers);
                let work: Work<'_, YieldJobResult> = match (&at, job.description()) {
                    (Some(at), YieldJobParams::GenerationJobParams(params)) => {
                        Box::pin(generate(at, &job, params, &stood, compiler, readers))
                    }
                    (None, YieldJobParams::AnchoredTextJobParams(params)) => {
                        Box::pin(give_text(&there.client, &job, params, &stood, readers))
                    }
                    (Some(_), YieldJobParams::AnchoredTextJobParams(_))
                    | (None, YieldJobParams::GenerationJobParams(_)) => not_served(&called),
                };
                let worked = holding.worked(&job, &called, work).await;
                holding.ended(job, worked, HeldYieldJob::complete).await
            }
        }
    });
    // A failure is said by now, of the job and in the log.
    if let Ok(outcome) = continuing(Some(&trace), named.in_its_span(held)).await {
        counting.ended(outcome);
    }
}

/// The work of a job the engine does not take, which a failure calls `called`.
/// No further attempt changes the jobs it takes.
fn not_served<'a, Done: Send + 'a>(called: &str) -> Work<'a, Done> {
    let not_served = DeterministicJobError::new(worker_messages_errors_not_served(called));
    Box::pin(std::future::ready(Err(WorkError::Refused(not_served))))
}

/// A job while it is held.
struct Holding<'a, 'there> {
    interruptions: &'a mut Interruptions<'there>,
    job_id: &'a JobId,
    /// What the job is said to be done with, as its attempt ends.
    instrument: &'a [Instrument],
    /// Where the job stands, as its work states it.
    stood: &'a Stood,
}

impl Holding<'_, '_> {
    /// Do the `work` of `job`, which a failure calls `called`: answers how it
    /// ended, or none where the job is to be given back unfinished.
    async fn worked<V, Done: Send>(
        &mut self,
        job: &Held<V>,
        called: &str,
        work: Work<'_, Done>,
    ) -> Option<Result<Ended<Done>, WorkError>> {
        // The dispatcher hands out what its worker takes. Where it handed out another, the two disagree about this job.
        let mut work = if job.accepted() {
            work
        } else {
            not_served(called)
        };
        let interruption = tokio::select! {
            biased;
            interruption = self.interruptions.next() => interruption,
            never = note_a_stop(job.cancelled(), self.job_id) => match never {},
            worked = work.as_mut() => return Some(worked),
        };
        match interruption.failure() {
            Some(ended) => Some(Err(WorkError::Ended(ended))),
            None if self.stood.has_sent() => Some(work.await),
            None => None,
        }
    }

    /// Say how the attempt at `job`, whose work ended as `worked` says, ended:
    /// `complete` it, let go of it, or fail it. A failure is said by now, of
    /// the job and in the log.
    async fn ended<V, Done>(
        &mut self,
        job: Held<V>,
        worked: Option<Result<Ended<Done>, WorkError>>,
        complete: impl AsyncFnOnce(
            Held<V>,
            Done,
            Option<Vec<Instrument>>,
        ) -> Result<JobReply, XynologError>,
    ) -> Result<JobOutcome, WorkError> {
        let instrument = Some(self.instrument.to_vec());
        let (said, outcome) = match worked {
            None => {
                // The claims give it back while it is held. Let go of first, it would be failed for that instead.
                self.interruptions.claims.stop().await;
                drop(job);
                return Ok(JobOutcome::Released);
            }
            Some(Ok(Ended::Completed(done))) => {
                let completing = complete(job, done, instrument);
                (self.said(completing).await, JobOutcome::Completed)
            }
            Some(Ok(Ended::Released(units))) => {
                let reached = JobReached {
                    completed_units: (!units.is_empty()).then_some(units),
                    unit_cursors: None,
                };
                let releasing = job.release(Some(reached), instrument);
                (self.said(releasing).await, JobOutcome::Released)
            }
            Some(Err(failure)) => {
                said::job_failed(self.job_id, &failure).write();
                let reported = self.reported(&failure);
                let failing = job.fail(failure.words(), reported, instrument);
                if let Err(unsaid) = self.said(failing).await {
                    said::failure_unsent(self.job_id, &unsaid).write();
                }
                return Err(failure);
            }
        };
        said.map(|()| outcome).inspect_err(|unsaid| {
            // The engine goes on all the same, so there is nothing more to say of the job.
            said::job_failed(self.job_id, unsaid).write();
            said::failure_unsent(self.job_id, unsaid).write();
        })
    }

    /// What the queue made of the job's end, which `saying` says.
    ///
    /// A service that stops waits for the answer no longer than its claims do.
    async fn said(
        &mut self,
        saying: impl Future<Output = Result<JobReply, XynologError>>,
    ) -> Result<(), WorkError> {
        let mut saying = pin!(saying);
        let answered = tokio::select! {
            biased;
            answered = saying.as_mut() => answered,
            Interruption::Stopped = self.interruptions.next() => {
                tokio::join!(saying, self.interruptions.claims.stop()).0
            }
        };
        let JobReply { accepted, job } = answered?;
        if accepted {
            Ok(())
        } else {
            Err(WorkError::Ended(WorkEnded::new(format!(
                "the attempt was over before: the job is {} by now",
                status_of(&job)
            ))))
        }
    }

    /// What is said of a job that failed so: the class, where it has one, and
    /// what this attempt stated of where the job stands.
    fn reported(&self, failure: &WorkError) -> JobFailure {
        let JobReached {
            completed_units,
            unit_cursors,
        } = self.stood.reached();
        JobFailure {
            completed_units,
            unit_cursors,
            failure_class: failure.class(),
        }
    }
}

/// How `job` stands, as the wire says it.
fn status_of(job: &Job) -> &'static str {
    match job {
        Job::JobPending(job) => job.status.as_str(),
        Job::JobRunning(job) => job.status.as_str(),
        Job::JobComplete(job) => job.status.as_str(),
        Job::JobFailed(job) => job.status.as_str(),
        Job::JobCancelled(job) => job.status.as_str(),
    }
}

/// Say in the log that the job is to stop, once it is. The work stops where it
/// can: nothing is ended here.
async fn note_a_stop(mut cancelled: watch::Receiver<bool>, job_id: &JobId) -> Infallible {
    if cancelled.wait_for(|cancelled| *cancelled).await.is_ok() {
        said::cancel_requested(job_id).write();
    }
    std::future::pending().await
}
