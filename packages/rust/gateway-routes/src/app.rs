//! What the binary makes at its start, and every route is served with.

use crate::archivist::Archivist;
use crate::composition::Composition;
use crate::http::ResponseHeaders;
use crate::rates::EmitRates;
use crate::refusals::Refusals;
use crate::tokens::KeyRing;
use std::sync::atomic::AtomicUsize;
use xynolog::types::GatewayConfig;
use xynolog_http_service::IssuerVerifier;

/// What the routes share.
pub struct App {
    pub config: GatewayConfig,
    pub keys: KeyRing,
    pub issuer: IssuerVerifier,
    pub archivist: Archivist,
    pub response_headers: ResponseHeaders,
    pub bus: Composition,
    pub emit_rates: EmitRates,
    pub refusals: Refusals,
    /// The bytes queued for every stream this process holds: what `capacity.queuedBytes` bounds.
    pub queued_bytes: AtomicUsize,
}
