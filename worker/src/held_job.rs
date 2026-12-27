//! One held job, from the claim that handed it over to its settle.
//!
//! The SDK's claiming is the worker's side of the queue: a held job says its
//! own lifecycle and settles once (WORKER-CONTRACT.md). What is done of it is
//! `xynolog_worker_jobs`'. This starts it, does it, and says how it went:
//! completed, with its result; cancelled, with the units it finished; or
//! failed, with the failure's class and where the job stood.
//!
//! What the worker is told meanwhile, that it is to stop or that the job has
//! stalled, ends the work where it stands: the worker's claims fail the job,
//! and nothing more is said of it. It does not end the settle. Work that is
//! done is said to be done, where a settle given up would have the queue hand
//! the job out again.

use std::convert::Infallible;
use std::ops::ControlFlow;
use std::pin::Pin;

use serde_json::json;
use tokio::sync::watch;
use xynolog::claims::{Claims, Held, HeldJob, HeldMarkJob, HeldYieldJob};
use xynolog::errors::XynologError;
use xynolog::service_texts::{
    worker_messages_errors_not_served, worker_messages_job_mark, worker_messages_job_yield,
};
use xynolog::trace::continuing;
use xynolog::transport::BoxFuture;
use xynolog::types::{
    Instrument, JobFailure, JobId, JobReached, MarkJobResult, YieldJobParams, YieldJobResult,
};
use xynolog_inference::client::InferenceClient;
use xynolog_worker_jobs::failure::{DeterministicJobError, WorkError};
use xynolog_worker_jobs::generation::generate;
use xynolog_worker_jobs::mark::{mark, motivation_of};
use xynolog_worker_jobs::text::give_text;
use xynolog_worker_jobs::work::{AtWork, Ended, Stood, yields_of};

use crate::engine::{DoesWith, There};
use crate::said;
use crate::telemetry::{JobOutcome, NamedJob};

/// How a held job was left.
enum Left<Why> {
    Settled(JobOutcome),
    Interrupted(Why),
}

/// The work of a job, which ends in what it completes with.
///
/// A future given to an async function is kept in its own twice over, and the
/// work goes through several: held by its address, it does not fill the stack
/// of the thread that does it.
type Work<'a, Done> = BoxFuture<'a, Result<Ended<Done>, WorkError>>;

/// Do `job`, handed over by `claims`, `there` and `with` what its engine does
/// its jobs with, and settle it.
///
/// A failure of the work is the job's, and is not answered here. What
/// `interrupted` says is answered once the job is failed for it.
pub(crate) async fn hold<Model: InferenceClient, Why>(
    there: &There,
    with: &DoesWith<Model>,
    claims: &Claims,
    job: HeldJob,
    interrupted: Pin<&mut impl Future<Output = Why>>,
) -> ControlFlow<Why> {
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
    let mut holding = Holding {
        claims,
        interrupted,
        job_id: &job_id,
        instrument: &instrument,
        stood: &stood,
    };
    let held = async {
        let at = match with {
            DoesWith::Model { model, .. } => Some(AtWork {
                client: &there.client,
                kb: &there.kb,
                model: &**model,
                instrument: &instrument,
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
                holding.settled(job, worked, HeldMarkJob::complete).await
            }
            HeldJob::Yield(job) => {
                let called = worker_messages_job_yield(yields_of(job.description()));
                let work: Work<'_, YieldJobResult> = match (&at, job.description()) {
                    (Some(at), YieldJobParams::GenerationJobParams(params)) => {
                        Box::pin(generate(at, &job, params, &there.compiler, &*there.readers))
                    }
                    (None, YieldJobParams::AnchoredTextJobParams(params)) => {
                        Box::pin(give_text(&there.client, &job, params, &*there.readers))
                    }
                    (Some(_), YieldJobParams::AnchoredTextJobParams(_))
                    | (None, YieldJobParams::GenerationJobParams(_)) => not_served(&called),
                };
                let worked = holding.worked(&job, &called, work).await;
                holding.settled(job, worked, HeldYieldJob::complete).await
            }
        }
    };
    let left = continuing(Some(&trace), named.in_its_span(held)).await;
    match left {
        Ok(Left::Settled(outcome)) => {
            counting.ended(outcome);
            ControlFlow::Continue(())
        }
        Ok(Left::Interrupted(why)) => ControlFlow::Break(why),
        // Said by now, of the job and in the log.
        Err(_) => ControlFlow::Continue(()),
    }
}

/// The work of a job the engine is not claimed for, which a failure calls
/// `called`. No further attempt changes the jobs it is claimed for.
fn not_served<'a, Done: Send + 'a>(called: &str) -> Work<'a, Done> {
    let not_served = DeterministicJobError::new(worker_messages_errors_not_served(called));
    Box::pin(std::future::ready(Err(WorkError::Refused(not_served))))
}

/// A job while it is held: whose claims handed it over, and what may
/// interrupt its work.
struct Holding<'a, Interrupted> {
    claims: &'a Claims,
    interrupted: Pin<&'a mut Interrupted>,
    job_id: &'a JobId,
    /// What the job is said to be done with, as it starts and as it is
    /// completed or failed.
    instrument: &'a [Instrument],
    /// Where the job stands, as its work states it.
    stood: &'a Stood,
}

impl<Interrupted: Future> Holding<'_, Interrupted> {
    /// Start `job`, which a failure calls `called`, and do its `work`:
    /// answers how that ended, or what interrupted it.
    async fn worked<V, Done: Send>(
        &mut self,
        job: &Held<V>,
        called: &str,
        work: Work<'_, Done>,
    ) -> Result<Result<Ended<Done>, WorkError>, Interrupted::Output> {
        let instrument = Some(self.instrument.to_vec());
        let from_its_start = async {
            job.start(instrument).await?;
            // The dispatcher hands out what the claim accepts. Where it handed out another, the two disagree about this job.
            let work = if job.accepted() {
                work
            } else {
                not_served(called)
            };
            work.await
        };
        tokio::select! {
            biased;
            why = self.interrupted.as_mut() => Err(why),
            never = note_a_cancellation(job.cancelled(), self.job_id) => match never {},
            worked = from_its_start => Ok(worked),
        }
    }

    /// Settle `job`, whose work ended as `worked` says: `complete` it, cancel
    /// it, or fail it. A failure is said by now, of the job and in the log.
    async fn settled<V, Done>(
        &self,
        job: Held<V>,
        worked: Result<Result<Ended<Done>, WorkError>, Interrupted::Output>,
        complete: impl AsyncFnOnce(Held<V>, Done, Option<Vec<Instrument>>) -> Result<(), XynologError>,
    ) -> Result<Left<Interrupted::Output>, WorkError> {
        let (settling, outcome) = match worked {
            Ok(Ok(Ended::Completed(done))) => {
                let completing = complete(job, done, Some(self.instrument.to_vec()));
                (completing.await, JobOutcome::Completed)
            }
            Ok(Ok(Ended::Cancelled(units))) => {
                let reached = JobReached {
                    completed_units: (!units.is_empty()).then_some(units),
                    unit_cursors: None,
                };
                (job.cancel(Some(reached)).await, JobOutcome::Cancelled)
            }
            Ok(Err(failure)) => {
                said::job_failed(self.job_id, &failure).write();
                self.fail(job, &failure).await;
                return Err(failure);
            }
            Err(why) => {
                // The claims fail it while it is held. Let go of first, it would be failed for that instead.
                self.claims.stop().await;
                return Ok(Left::Interrupted(why));
            }
        };
        settling.map(|()| Left::Settled(outcome)).map_err(|unsaid| {
            // The job is released all the same, so there is nothing more to say of it.
            let failure = WorkError::from(unsaid);
            said::job_failed(self.job_id, &failure).write();
            failure
        })
    }

    /// Say that `job` failed: how, in which class where it has one, and what
    /// this attempt stated of where the job stands.
    async fn fail<V>(&self, job: Held<V>, failure: &WorkError) {
        let JobReached {
            completed_units,
            unit_cursors,
        } = self.stood.reached();
        let reported = JobFailure {
            completed_units,
            unit_cursors,
            failure_class: failure.class(),
        };
        let instrument = Some(self.instrument.to_vec());
        if let Err(unsaid) = job.fail(failure.words(), reported, instrument).await {
            // The job is released, and the dispatcher's sweep concludes it.
            said::failure_unsent(self.job_id, &unsaid).write();
        }
    }
}

/// Say in the log that a cancellation has named the job, once one does. The
/// work stops where it can: nothing is ended here.
async fn note_a_cancellation(mut cancelled: watch::Receiver<bool>, job_id: &JobId) -> Infallible {
    if cancelled.wait_for(|cancelled| *cancelled).await.is_ok() {
        said::cancel_requested(job_id).write();
    }
    std::future::pending().await
}
