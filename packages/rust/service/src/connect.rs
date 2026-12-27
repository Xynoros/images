//! Connecting to what a service cannot start without, and how long it waits
//! for an answer.
//!
//! A service that starts connects to what it reads or writes for as long as
//! it runs: its graph database, its vector index. Each is given one minute
//! to answer, the same minute in every service. What has not answered by
//! then ends the start: the service says what did not answer and exits, to
//! be started again by whatever supervises it.

use serde_json::json;
use std::fmt::{self, Display};
use std::future::Future;
use std::time::Duration;
use tokio_util::sync::CancellationToken;

/// How long what a service connects to is given to answer when the service
/// starts. Past it the service exits, to be started again.
const CONNECT_WITHIN: Duration = Duration::from_secs(60);

/// What a service connects to did not answer within the minute a start
/// waits. Its words are what the service says before it exits.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotConnected {
    what: String,
}

impl Display for NotConnected {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "The {} did not answer within {} seconds",
            self.what,
            CONNECT_WITHIN.as_secs()
        )
    }
}

impl std::error::Error for NotConnected {}

/// What `connecting` answers, waited for as long as a start waits and no
/// longer.
///
/// `what` is what is being connected to, as the refusal names it after
/// `The`: `graph database`. Where it has not answered in time, what was
/// waiting on it is dropped.
pub async fn connected<T>(
    what: &str,
    connecting: impl Future<Output = T>,
) -> Result<T, NotConnected> {
    tokio::time::timeout(CONNECT_WITHIN, connecting)
        .await
        .map_err(|_| NotConnected {
            what: what.to_owned(),
        })
}

/// Whether the graph database that `connecting` connects to did, before
/// `stopping` was cancelled. `kind` is the kind of database it is, as the wire
/// spells it.
pub async fn graph_connected<E: Display>(
    connecting: impl Future<Output = Result<(), E>>,
    kind: &str,
    stopping: &CancellationToken,
) -> Result<bool, String> {
    let connecting = connected("graph database", connecting);
    let Some(reached) = stopping.run_until_cancelled(connecting).await else {
        return Ok(false);
    };
    reached
        .map_err(|e| e.to_string())?
        .map_err(|e| format!("cannot connect to the graph database: {e}"))?;
    xynolog_logging::info("Graph database ready", json!({ "type": kind }));
    Ok(true)
}
