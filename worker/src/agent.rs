//! The service's agent at one knowledge base, for one life of it: signed in
//! there, the knowledge base confirmed, and put to work over a stream of its
//! own (WORKER-SERVICE.md § The agent).

use std::sync::Arc;

use tokio::task::JoinSet;
use tokio_util::sync::CancellationToken;
use xynolog::bus::reply_channels_for;
use xynolog::channels::{
    BrowseAnnotationRequested, BrowseResourceRequested, Channel, JobListRequested,
};
use xynolog::claims::{JOB_CLAIM_CHANNELS, JOB_COMMIT_CHANNELS};
use xynolog::retry::REFRESH;
use xynolog::timing::JOB_CLAIM_TIMEOUT;
use xynolog_http_transport::agent::AgentSignInError;
use xynolog_inference::client::InferenceClient;

use crate::engine::{EngineAtWork, There};
use crate::unserved::Unserved;

/// What the agent's stream names: what claiming and committing read, and the
/// replies to what a job asks itself: a read of a resource and of an
/// annotation, and which jobs the queue has for a resource.
pub(crate) fn channels() -> Vec<&'static str> {
    JOB_CLAIM_CHANNELS
        .into_iter()
        .chain(JOB_COMMIT_CHANNELS)
        .chain(reply_channels_for(&[
            BrowseResourceRequested::NAME,
            BrowseAnnotationRequested::NAME,
            JobListRequested::NAME,
        ]))
        .collect()
}

/// Work `there` with `engines` until `stopping` is cancelled, and close its
/// client.
///
/// Each engine claims and works in a task of its own: what one does with its
/// processor holds up no other. Trouble that one of them meets ends the work
/// of all, and each says that the job it holds failed. The queue is given as
/// long to answer that as it is given to answer a claim. What it has not
/// answered by then, the engine says in the agent's next life here.
pub(crate) async fn work<Model: InferenceClient + 'static>(
    there: &Arc<There>,
    engines: &[Arc<EngineAtWork<Model>>],
    stopping: &CancellationToken,
) -> Result<(), Unserved> {
    let mut working = JoinSet::new();
    for engine in engines {
        let (engine, there, stopping) = (engine.clone(), there.clone(), stopping.clone());
        working.spawn(async move { engine.work(&there, &stopping).await });
    }
    let mut every_engine = Box::pin(async {
        while let Some(ended) = working.join_next().await {
            ended.expect("nothing aborts an engine, and a panic ends the process");
        }
    });
    let unanswered = async {
        there.in_trouble().await;
        tokio::time::sleep(JOB_CLAIM_TIMEOUT).await;
    };
    let ended = tokio::select! {
        biased;
        () = every_engine.as_mut() => true,
        () = unanswered => false,
    };
    there.client.close().await;
    if !ended {
        every_engine.await;
    }
    there
        .trouble()
        .map_or(Ok(()), |why| Err(Unserved::Trouble(why)))
}

/// A sign-in there that failed: refused, or trouble, as the SDK's own renewal
/// takes one.
///
/// An answer the `refresh` rule does not try again is a verdict, which the
/// same account gets again. No answer, and one the rule tries again, is
/// trouble.
pub(crate) fn unsigned(failure: &AgentSignInError) -> Unserved {
    let said = xynolog_logging::chain(failure);
    if REFRESH.retryable(&failure.retry_facts()) {
        Unserved::Trouble(said)
    } else {
        Unserved::Refused(said)
    }
}
