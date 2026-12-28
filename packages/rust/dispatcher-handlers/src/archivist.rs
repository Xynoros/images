//! What the dispatcher asks the Archivist: the knowledge base's vocabulary,
//! and to append what becomes of a job to the log of its resource.

use crate::refusal::Refusal;
use std::future::Future;
use std::time::Duration;
use xynolog::bus::Bus;
use xynolog::channels::{
    BrowseEntityTypesRequested, BrowseTagSchemasRequested, Channel, JobAppend, Request,
};
use xynolog::errors::{BusRequestErrorCode, RequestFailure, relayed_failure_code};
use xynolog::types::{
    BrowseEntityTypesRequest, BrowseTagSchemasRequest, CommandErrorCode, JobAppendCommand,
    JobAppendOkResponse, TagSchema,
};

/// Why the Archivist did not say how a job stands.
#[derive(Debug, Clone, PartialEq)]
pub enum Unrecorded {
    /// It does not hold the job's resource, in these words.
    NoSuchResource(String),
    /// It could not append the event, or was not there to, for this reason.
    Refused(String),
    /// It did not answer in time.
    NoAnswer,
}

/// Both reads of the vocabulary are made afresh for each job that needs one:
/// a read that fails is the refusal, with its code.
pub trait Archivist: Send + Sync + 'static {
    fn entity_types(&self) -> impl Future<Output = Result<Vec<String>, Refusal>> + Send;
    fn tag_schemas(&self) -> impl Future<Output = Result<Vec<TagSchema>, Refusal>> + Send;

    /// Append what becomes of a job, or only ask how it stands. The answer is
    /// waited for no longer than `within`.
    fn append(
        &self,
        command: &JobAppendCommand,
        within: Duration,
    ) -> impl Future<Output = Result<JobAppendOkResponse, Unrecorded>> + Send;
}

/// The channels `ArchivistOnTheBus` asks on: a stream it asks over names the
/// replies to them.
pub const ASKED: [&str; 3] = [
    BrowseEntityTypesRequested::NAME,
    BrowseTagSchemasRequested::NAME,
    JobAppend::NAME,
];

/// The Archivist, asked over the bus.
pub struct ArchivistOnTheBus {
    bus: Bus,
}

impl ArchivistOnTheBus {
    pub fn new(bus: Bus) -> ArchivistOnTheBus {
        ArchivistOnTheBus { bus }
    }

    /// A failure it answers is the refusal, message and code; a failure only
    /// this side knows states no code.
    async fn read<R: Request>(
        &self,
        request: &R::Payload,
    ) -> Result<<R::Result as Channel>::Payload, Refusal> {
        self.bus
            .request::<R>(request, None)
            .await
            .map_err(|error| Refusal {
                message: error.to_string(),
                code: relayed_failure_code(&error.into()),
            })
    }
}

impl Archivist for ArchivistOnTheBus {
    async fn entity_types(&self) -> Result<Vec<String>, Refusal> {
        let result = self
            .read::<BrowseEntityTypesRequested>(&BrowseEntityTypesRequest {})
            .await?;
        Ok(result.response.entity_types)
    }

    async fn tag_schemas(&self) -> Result<Vec<TagSchema>, Refusal> {
        let result = self
            .read::<BrowseTagSchemasRequested>(&BrowseTagSchemasRequest {})
            .await?;
        Ok(result.response.tag_schemas)
    }

    async fn append(
        &self,
        command: &JobAppendCommand,
        within: Duration,
    ) -> Result<JobAppendOkResponse, Unrecorded> {
        let answer = self.bus.request::<JobAppend>(command, Some(within)).await;
        answer.map(|ok| ok.response).map_err(|error| {
            let message = error.to_string();
            if matches!(&error, RequestFailure::Bus(bus) if bus.code == BusRequestErrorCode::Timeout)
            {
                return Unrecorded::NoAnswer;
            }
            match relayed_failure_code(&error.into()) {
                Some(CommandErrorCode::NotFound) => Unrecorded::NoSuchResource(message),
                Some(_) | None => Unrecorded::Refused(message),
            }
        })
    }
}
