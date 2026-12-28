//! An engine of a knowledge base: the one worker it is listed as there for as
//! long as the service runs, and its work over one life of the agent. It claims
//! its own jobs, and does each with its model, or with the programs that read
//! files, one at a time (WORKER-SERVICE.md § The agent).

use std::convert::Infallible;
use std::future::pending;
use std::sync::Arc;

use tokio::sync::watch;
use tokio_util::sync::CancellationToken;
use xynolog::claims::{Claims, HeldJob, Worker};
use xynolog::client::XynologClient;
use xynolog::prelude::JobNamespace;
use xynolog::types::{
    ConnectionState, Engine, Instrument, JobFilter, JobYield, KbDid, WorkerEngineConfig,
    WorkerEngineHealth, YieldJobFilter, YieldJobFilterParams,
};
use xynolog_inference::client::InferenceClient;
use xynolog_inference::said::limits_unlearned;
use xynolog_pdf_text::extraction::ReadsPdfs;
use xynolog_typst::TypstCompiler;
use xynolog_worker_jobs::instrument::instrument;

use crate::held_job::hold;
use crate::interruptions::{Interruption, Interruptions};
use crate::said;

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
    /// The trouble there, once one of its engines has met some: it ends the
    /// work of all.
    pub(crate) trouble: watch::Sender<Option<String>>,
}

impl There {
    /// An engine met trouble, which `why` says. What the first met is what
    /// ends the life.
    pub(crate) fn meets_trouble(&self, why: &str) {
        self.trouble.send_if_modified(|trouble| {
            trouble.is_none() && {
                *trouble = Some(why.to_owned());
                true
            }
        });
    }

    /// The trouble there, once there is some.
    pub(crate) async fn in_trouble(&self) -> String {
        let mut trouble = self.trouble.subscribe();
        let met = trouble.wait_for(Option::is_some).await;
        let met = met.expect("this holds what tells of it").clone();
        met.expect("it was waited for")
    }

    /// The trouble there, if any has been met.
    pub(crate) fn trouble(&self) -> Option<String> {
        self.trouble.borrow().clone()
    }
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

/// An engine of one knowledge base, from the service's start to its end. A job
/// whose end one life of the agent could not say is the worker's still in the
/// next.
pub(crate) struct ListedEngine<Model> {
    with: Arc<DoesWith<Model>>,
    worker: Worker,
}

impl<Model> ListedEngine<Model> {
    /// The engine `stated`, which does its jobs `with` that.
    pub(crate) fn new(
        stated: &WorkerEngineConfig,
        with: Arc<DoesWith<Model>>,
    ) -> ListedEngine<Model> {
        let engine = match &*with {
            DoesWith::Model { engine, .. } => Some(engine.clone()),
            DoesWith::Programs(_) => None,
        };
        ListedEngine {
            with,
            worker: Worker::new(accepts(stated), engine, None),
        }
    }

    /// It at work in one life of the agent, whose client is `client`. Nothing
    /// is said there, and nothing claimed, until it is put to work.
    pub(crate) fn at_work(&self, client: &XynologClient) -> EngineAtWork<Model> {
        EngineAtWork {
            with: self.with.clone(),
            worker: self.worker.clone(),
            claims: client.job.claim(&self.worker, None),
        }
    }
}

/// The jobs an engine of the document takes (G3). One that reads files takes
/// those that yield the text of a file of each type it reads.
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

pub(crate) struct EngineAtWork<Model> {
    with: Arc<DoesWith<Model>>,
    worker: Worker,
    /// Its claims, of the jobs its document offers it and no other.
    claims: Claims,
}

impl<Model: InferenceClient> EngineAtWork<Model> {
    /// What it says of itself: which model it has, where it has one, the jobs
    /// it takes, and what its claims say of themselves.
    pub(crate) fn health(&self) -> WorkerEngineHealth {
        self.claims.health()
    }

    /// Claim the engine's jobs and do each, until `stopping` is cancelled or
    /// there is trouble `there`.
    ///
    /// However it ends, a job still held has its end said first, and no other
    /// is claimed.
    pub(crate) async fn work(&self, there: &There, stopping: &CancellationToken) {
        let ended = tokio::select! {
            biased;
            never = self.states_its_limits(there) => match never {},
            ended = self.claim_and_do(there, stopping) => ended,
        };
        if let Interruption::Stopped = ended {
            self.claims.stop().await;
        }
    }

    async fn claim_and_do(&self, there: &There, stopping: &CancellationToken) -> Interruption {
        let mut interruptions = Interruptions::of(there, &self.claims, stopping);
        loop {
            let handed = tokio::select! {
                biased;
                interruption = interruptions.next() => return interruption,
                handed = self.claims.next() => handed,
            };
            match handed {
                None => there.meets_trouble(NOTHING_MORE),
                Some(Ok(job)) => hold(there, &self.with, job, &mut interruptions).await,
                Some(Err(refusal)) => said::claim_declined(&there.domain, &refusal).write(),
            }
        }
    }

    /// Have the engine listed with what its model takes and writes, once that
    /// is known, whoever learned it.
    ///
    /// The provider is asked as the stream opens, and asked again only as it
    /// opens again, where it did not say (M3). A job that needs the answer
    /// asks for itself.
    async fn states_its_limits(&self, there: &There) -> Infallible {
        if let DoesWith::Model { engine, model } = &*self.with {
            let asking = async {
                let mut state = there.client.state();
                while state
                    .wait_for(|state| *state == ConnectionState::Open)
                    .await
                    .is_ok()
                {
                    match model.limits().await {
                        Ok(_) => break,
                        Err(unlearned) => limits_unlearned(engine, &unlearned).write(),
                    }
                    if state.changed().await.is_err() {
                        break;
                    }
                }
            };
            let stating = async { self.worker.set_limits(model.known_limits().await.wire) };
            tokio::join!(asking, stating);
        }
        pending().await
    }
}

/// Why nothing more can be claimed over a stream that has ended.
pub(crate) const NOTHING_MORE: &str = "the stream there ended: nothing more can be claimed";
