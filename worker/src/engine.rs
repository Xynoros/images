//! One engine at work at a knowledge base: it claims its own jobs there, and
//! does each with its model, or with the programs that read files, one at a
//! time (WORKER-SERVICE.md § The agent).

use std::pin::pin;
use std::sync::Arc;

use tokio_util::sync::CancellationToken;
use xynolog::claims::{Claims, HeldJob};
use xynolog::client::XynologClient;
use xynolog::errors::BusRequestErrorCode;
use xynolog::prelude::JobNamespace;
use xynolog::types::{
    ClaimOptions, Engine, HeldJobStall, Instrument, JobFilter, JobYield, KbDid, WorkerEngineConfig,
    WorkerEngineHealth, YieldJobFilter, YieldJobFilterParams,
};
use xynolog_inference::client::InferenceClient;
use xynolog_pdf_text::extraction::ReadsPdfs;
use xynolog_typst::TypstCompiler;
use xynolog_worker_jobs::instrument::instrument;

use crate::held_job::hold;
use crate::said;
use crate::unserved::Unserved;

/// Where an engine works: what every engine of one life of the agent at a
/// knowledge base has in common.
pub(crate) struct There {
    /// The client over the agent's stream there.
    pub(crate) client: Arc<XynologClient>,
    pub(crate) kb: KbDid,
    pub(crate) domain: String,
    pub(crate) compiler: Arc<TypstCompiler>,
    /// What reads a PDF for its text: one that a job is for, and one that a
    /// job has made.
    pub(crate) readers: Arc<dyn ReadsPdfs>,
}

/// What an engine does its jobs with.
pub(crate) enum DoesWith<Model> {
    /// The model `engine` names, which is asked.
    Model { engine: Engine, model: Arc<Model> },
    /// The programs that read a file for its text, which its jobs are said to
    /// be done with.
    Programs(Vec<Instrument>),
}

impl<Model: InferenceClient> DoesWith<Model> {
    /// What `job` is said to be done with. Each job's own: a generation states
    /// how its model is to be set.
    pub(crate) fn instrument(&self, job: &HeldJob) -> Vec<Instrument> {
        match self {
            DoesWith::Model { model, .. } => instrument(&**model, job),
            DoesWith::Programs(programs) => programs.clone(),
        }
    }
}

pub(crate) struct EngineAtWork<Model> {
    pub(crate) with: Arc<DoesWith<Model>>,
    /// Its claims, of the jobs its document offers it and no other.
    claims: Claims,
}

/// The jobs an engine of the document claims (G3). One that reads files
/// claims those that yield the text of a file of each type it reads.
fn accepts(stated: &WorkerEngineConfig) -> Vec<JobFilter> {
    match stated {
        WorkerEngineConfig::WorkerModelEngineConfig(stated) => stated.jobs.clone(),
        WorkerEngineConfig::WorkerReaderEngineConfig(stated) => {
            let for_its_text = |media_type| {
                JobFilter::YieldJobFilter(YieldJobFilter::new(YieldJobFilterParams {
                    media_type: Some(media_type),
                    ..YieldJobFilterParams::new(JobYield::AnchoredText)
                }))
            };
            stated.reads.iter().copied().map(for_its_text).collect()
        }
    }
}

impl<Model: InferenceClient> EngineAtWork<Model> {
    /// The engine `stated`, which does its jobs `with` that, to claim over
    /// `client`. Nothing is claimed until it is put to work.
    pub(crate) fn new(
        stated: &WorkerEngineConfig,
        with: Arc<DoesWith<Model>>,
        client: &XynologClient,
    ) -> EngineAtWork<Model> {
        EngineAtWork {
            with,
            claims: client.job.claim(ClaimOptions::new(accepts(stated))),
        }
    }

    /// What it says of itself: which model it has, where it has one, the jobs
    /// it claims, and what its claims say of themselves.
    pub(crate) fn health(&self) -> WorkerEngineHealth {
        self.claims.health(match &*self.with {
            DoesWith::Model { engine, .. } => Some(engine.clone()),
            DoesWith::Programs(_) => None,
        })
    }

    /// Claim the engine's jobs and do each, until `stopping` is cancelled.
    ///
    /// However it ends, a job still held is failed first, and no other is
    /// claimed.
    pub(crate) async fn work(
        &self,
        there: &There,
        stopping: &CancellationToken,
    ) -> Result<(), Unserved> {
        let ended = self.claim_and_do(there, stopping).await;
        self.claims.stop().await;
        ended
    }

    async fn claim_and_do(
        &self,
        there: &There,
        stopping: &CancellationToken,
    ) -> Result<(), Unserved> {
        let mut interrupted = pin!(self.interrupted(stopping));
        loop {
            let handed = tokio::select! {
                biased;
                why = interrupted.as_mut() => return why,
                handed = self.claims.next() => handed,
            };
            match handed {
                None => return Err(nothing_more()),
                Some(Ok(job)) => {
                    let left = hold(there, &self.with, &self.claims, job, interrupted.as_mut());
                    if let Some(why) = left.await.break_value() {
                        return why;
                    }
                }
                Some(Err(refusal)) if refusal.code == Some(BusRequestErrorCode::Unauthorized) => {
                    return Err(Unserved::Refused(
                        "a claim there was refused as unauthorized: this worker's grant there is gone"
                            .to_owned(),
                    ));
                }
                Some(Err(refusal)) => said::claim_declined(&there.domain, &refusal).write(),
            }
        }
    }

    /// Told to stop, the job held has stalled, or the claiming has ended with
    /// its stream.
    ///
    /// A held job that shows no activity is wedged: an engine that never
    /// settles never claims again.
    async fn interrupted(&self, stopping: &CancellationToken) -> Result<(), Unserved> {
        let mut stalls = self.claims.stalled();
        tokio::select! {
            biased;
            () = stopping.cancelled() => Ok(()),
            stalled = stalls.next() => Err(match stalled {
                Some(Ok(stall)) => Unserved::Trouble(said_of(&stall)),
                // Claiming reports one stall of each job it holds, one job at a time: none is missed.
                Some(Err(missed)) => unreachable!("a stall was missed: {missed:?}"),
                None => nothing_more(),
            }),
        }
    }
}

fn nothing_more() -> Unserved {
    Unserved::Trouble("the stream there ended: nothing more can be claimed".to_owned())
}

fn said_of(stall: &HeldJobStall) -> String {
    format!(
        "the job {} ({}), held since {}, has shown no activity since {}: {} ms, past {} ms",
        stall.job_id,
        stall.job_type.as_str(),
        stall.held_since,
        stall.last_activity_at,
        stall.silent_for_ms,
        stall.threshold_ms
    )
}
