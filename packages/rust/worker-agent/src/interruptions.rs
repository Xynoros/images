//! What ends an engine's work at a knowledge base from outside it: the service
//! is told to stop, the job it holds has stalled, or there is trouble there,
//! which one engine's stall is to every other (WORKER-SERVICE.md § Stopping,
//! R3).

use tokio::sync::watch;
use tokio_util::sync::CancellationToken;
use xynolog::claims::Claims;
use xynolog::service_texts::{
    worker_messages_errors_base_in_trouble, worker_messages_errors_job_stalled,
};
use xynolog::timing::HELD_JOB_STALL;
use xynolog::transport::Events;
use xynolog::types::HeldJobStall;
use xynolog_worker_jobs::failure::WorkEnded;

use crate::engine::{NOTHING_MORE, There};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Interruption {
    /// The service is told to stop.
    Stopped,
    /// The job the engine holds has shown no activity for too long. It is
    /// wedged, and an engine that never ends its job never claims again.
    Stalled,
    /// There is trouble at the knowledge base, which this says.
    Trouble(String),
}

impl Interruption {
    /// What the job the engine holds fails with for it. None where the service
    /// stops: the job is given back then, and has not failed.
    pub(crate) fn failure(&self) -> Option<WorkEnded> {
        let words = match self {
            Interruption::Stopped => return None,
            Interruption::Stalled => {
                worker_messages_errors_job_stalled(&(HELD_JOB_STALL.as_secs() / 60).to_string())
            }
            Interruption::Trouble(why) => worker_messages_errors_base_in_trouble(why),
        };
        Some(WorkEnded::new(words))
    }
}

/// What interrupts one engine's work, and has. The first that comes is what
/// ends it, and from then on the engine takes no more jobs.
pub(crate) struct Interruptions<'a> {
    there: &'a There,
    pub(crate) claims: &'a Claims,
    pub(crate) stopping: &'a CancellationToken,
    stalls: Events<HeldJobStall>,
    trouble: watch::Receiver<Option<String>>,
    first: Option<Interruption>,
}

impl<'a> Interruptions<'a> {
    pub(crate) fn of(
        there: &'a There,
        claims: &'a Claims,
        stopping: &'a CancellationToken,
    ) -> Interruptions<'a> {
        Interruptions {
            there,
            claims,
            stopping,
            stalls: claims.stalled(),
            trouble: there.trouble.subscribe(),
            first: None,
        }
    }

    /// What ends the engine's work, once something does: the same however
    /// often it is asked.
    pub(crate) async fn next(&mut self) -> Interruption {
        if let Some(first) = &self.first {
            return first.clone();
        }
        let first = self.comes().await;
        self.claims.take_no_more();
        self.first = Some(first.clone());
        first
    }

    async fn comes(&mut self) -> Interruption {
        let stalled = tokio::select! {
            biased;
            () = self.stopping.cancelled() => return Interruption::Stopped,
            stalled = self.stalls.next() => stalled,
            met = self.trouble.wait_for(Option::is_some) => {
                let met = met.expect("the engines of a life hold what tells of it").clone();
                return Interruption::Trouble(met.expect("it was waited for"));
            }
        };
        match stalled {
            Some(Ok(stall)) => {
                self.there.meets_trouble(&said_of(&stall));
                Interruption::Stalled
            }
            // Claiming reports one stall of each job it holds, one job at a time: none is missed.
            Some(Err(missed)) => unreachable!("a stall was missed: {missed:?}"),
            None => {
                self.there.meets_trouble(NOTHING_MORE);
                Interruption::Trouble(NOTHING_MORE.to_owned())
            }
        }
    }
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
