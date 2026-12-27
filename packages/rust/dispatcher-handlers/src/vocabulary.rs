//! The knowledge base's vocabulary (`crate::admission::Vocabulary`), read
//! from the Archivist over the bus.

use crate::admission::{Refusal, Vocabulary};
use xynolog::bus::Bus;
use xynolog::channels::{BrowseEntityTypesRequested, BrowseTagSchemasRequested, Channel, Request};
use xynolog::errors::relayed_failure_code;
use xynolog::types::{BrowseEntityTypesRequest, BrowseTagSchemasRequest, TagSchema};

/// The channels `BusReads` asks on: a stream it reads over names the replies
/// to them.
pub const READS: [&str; 2] = [
    BrowseEntityTypesRequested::NAME,
    BrowseTagSchemasRequested::NAME,
];

/// The vocabulary, read from the Archivist over the bus. A failure it answers
/// is the refusal, message and code; a failure only this side knows states no code.
pub struct BusReads {
    bus: Bus,
}

impl BusReads {
    pub fn new(bus: Bus) -> BusReads {
        BusReads { bus }
    }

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

impl Vocabulary for BusReads {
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
}
