//! The Xynolog gateway, as a program: it is started on its configuration, and
//! serves `xynolog-gateway-routes`' routes over the signal plane it names.
//! Everything the gateway needs is checked before it listens, and a gateway
//! that lacks any of it exits non-zero without serving, saying what is missing
//! and never a secret it was given.

#![forbid(unsafe_code)]
#![cfg_attr(
    not(test),
    deny(
        clippy::arithmetic_side_effects,
        clippy::indexing_slicing,
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic
    )
)]

mod config;

use config::{DOCUMENT, SignalConfig, read_gateway_config};
use serde_json::json;
use socket2::{Domain, Protocol, Socket, Type};
use std::future::Future;
use std::net::{Ipv6Addr, SocketAddr};
use std::sync::Arc;
use std::sync::atomic::AtomicUsize;
use std::time::Duration;
use xynolog::identity;
use xynolog::types::GatewayConfig;
use xynolog_core::config::from_environment;
use xynolog_gateway_nats::NatsPlane;
use xynolog_gateway_routes::app::App;
use xynolog_gateway_routes::archivist::{self, Archivist};
use xynolog_gateway_routes::composition::compose;
use xynolog_gateway_routes::http::ResponseHeaders;
use xynolog_gateway_routes::limits::limits;
use xynolog_gateway_routes::rates::EmitRates;
use xynolog_gateway_routes::refusals::Refusals;
use xynolog_gateway_routes::tokens::{KeyRing, require_jwt_secret};
use xynolog_gateway_routes::{metrics, routes};
use xynolog_gateway_signal::SignalPlane;
use xynolog_gateway_signal::in_process::InProcessPlane;
use xynolog_http_service::{IssuerVerifier, KeyTimings};
use xynolog_http_transport::service_account::{Credential, SecretCredential};
use xynolog_service::program;
use xynolog_service::stopping::told_to_stop;
use xynolog_service_account::service_account;

// jemalloc, not musl's malloc: under load musl's is the gateway's bottleneck
// (gateway/bench/load.sh measures the difference, docs/TESTING.md has it).
#[global_allocator]
static ALLOCATOR: tikv_jemallocator::Jemalloc = tikv_jemallocator::Jemalloc;

/// Bound on a round trip to the broker, at boot and at shutdown: one
/// ping to a reachable broker takes milliseconds; a dead one never answers.
const BROKER_DEADLINE: Duration = Duration::from_secs(10);

async fn within<T>(
    what: &str,
    refusal: &str,
    work: impl Future<Output = Result<T, String>>,
) -> Result<T, String> {
    match tokio::time::timeout(BROKER_DEADLINE, work).await {
        Ok(Ok(value)) => Ok(value),
        Ok(Err(error)) => Err(format!("{what}: {error}\n{refusal}")),
        Err(_) => Err(format!(
            "{what} did not complete within {} s. {refusal}",
            BROKER_DEADLINE.as_secs()
        )),
    }
}

/// The gateway, from what it is started with until it is told to stop: the
/// status it exits with, or why it does not start.
fn boot() -> Result<i32, String> {
    let (config, signal) =
        read_gateway_config(std::env::args().skip(1)).map_err(|e| e.to_string())?;
    let keys = KeyRing::new(require_jwt_secret()?, config.kb.domain.clone())?;
    let (client_id, client_secret) = service_account(&DOCUMENT).map_err(|e| e.to_string())?;
    xynolog_logging::initialize(config.log_level, config.log_format);
    let kb = identity::kb_did(&config.kb.domain).map_err(|e| e.to_string())?;
    let credential = SecretCredential {
        issuer: config.identity.issuer.clone(),
        client_id,
        client_secret,
    };
    let serving = serve(config, signal, keys, credential);
    program::run(DOCUMENT.service, Some(&kb), serving).map(|()| 0)
}

fn shutting_down() {
    xynolog_logging::info("Shutting down", json!({}));
}

async fn serve(
    config: GatewayConfig,
    signal: SignalConfig,
    keys: KeyRing,
    credential: SecretCredential,
) -> Result<(), String> {
    let stopping = told_to_stop().map_err(|e| e.to_string())?;
    let response_headers = ResponseHeaders::read()?;
    let http = program::http_client()?;
    let undeclared = archivist::undeclared_calls();
    if !undeclared.is_empty() {
        return Err(format!(
            "The gateway calls Archivist operations its spec does not declare: {}",
            undeclared.join(", ")
        ));
    }
    let issuer = IssuerVerifier::new(
        config.identity.issuer.clone(),
        identity::kb_resource(&config.kb.domain),
        KeyTimings {
            max_age: Duration::from_secs(limits().key_set_max_age_seconds),
            refetch_cooldown: Duration::from_secs(limits().key_refetch_cooldown_seconds),
            fetch_deadline: Duration::from_secs(limits().key_fetch_deadline_seconds),
        },
        http.clone(),
    );
    let archivist = Archivist::new(
        &config.archivist.host,
        config.archivist.port,
        Credential::Secret(credential),
        http,
    )?;

    let (plane, driver): (Arc<dyn SignalPlane>, &str) = match &signal {
        SignalConfig::InProcess => (Arc::new(InProcessPlane::new()), "in-process"),
        SignalConfig::Nats {
            servers,
            user_env,
            password_env,
        } => {
            let user = user_env
                .as_deref()
                .map(|name| from_environment("/signal/userEnv", name))
                .transpose()
                .map_err(|e| e.to_string())?;
            let password = password_env
                .as_deref()
                .map(|name| from_environment("/signal/passwordEnv", name))
                .transpose()
                .map_err(|e| e.to_string())?;
            let connecting = NatsPlane::connect(servers, user, password);
            let Some(connected) = stopping.run_until_cancelled(connecting).await else {
                shutting_down();
                return Ok(());
            };
            (Arc::new(connected?), "nats")
        }
    };
    xynolog_logging::info("Signal Plane driver selected", json!({ "driver": driver }));
    let composing = within(
        "Signal Plane composition",
        "The broker did not open the gateway's tables and confirm its subscription; it must be reachable, with JetStream enabled.",
        compose(plane.clone()),
    );
    let Some(composed) = stopping.run_until_cancelled(composing).await else {
        shutting_down();
        return Ok(());
    };
    let bus = composed?;
    xynolog_logging::info("Signal Plane ready", json!({ "driver": driver }));

    let ledger = bus.ledger.clone();
    metrics::register_correlation_size(move || ledger.occupancy());

    let mismatches = routes::mismatches();
    if !mismatches.is_empty() {
        let lines: Vec<String> = mismatches.iter().map(|m| format!("  - {m}")).collect();
        return Err(format!(
            "The gateway's routes are not its spec's operations:\n{}\nThe spec is the route table: declare a route in protocol/specs/src before serving it, and serve every operation it declares.",
            lines.join("\n")
        ));
    }

    let port = config.port;
    let app = Arc::new(App {
        config,
        keys,
        issuer,
        archivist,
        response_headers,
        bus,
        emit_rates: EmitRates::default(),
        refusals: Refusals::default(),
        queued_bytes: AtomicUsize::new(0),
    });
    let listener = listen(port).map_err(|e| format!("cannot listen on port {port}: {e}"))?;
    xynolog_logging::info(
        "Xynolog Gateway ready",
        json!({
            "url": format!("http://localhost:{port}/api"),
            "capacity": {
                "queuedBytes": app.config.capacity.queued_bytes,
                "connections": app.config.capacity.connections,
            },
        }),
    );
    xynolog_logging::info(
        "Auth posture: bearer-only, open CORS",
        json!({ "cors": "any origin (*)", "credentials": "disabled", "auth": "Authorization: Bearer; media tokens via ?token= for /api/resources/:id" }),
    );

    xynolog_http_service::serve(
        listener,
        routes::router(app.clone()),
        app.config.capacity.connections as usize,
        Duration::from_secs(limits().request_head_seconds),
        Duration::from_secs(limits().idle_connection_seconds),
        || metrics::record_refused("connections"),
        stopping.cancelled(),
    )
    .await;
    shutting_down();
    // Drain what this connection already wrote before it goes with the
    // process: best effort, bounded, and said when it does not finish.
    if tokio::time::timeout(BROKER_DEADLINE, app.bus.plane.flush())
        .await
        .is_err()
    {
        xynolog_logging::warn(
            "Signal Plane drain timed out; in-flight frames may be lost",
            json!({}),
        );
    }
    xynolog_logging::info("Shutdown complete", json!({}));
    Ok(())
}

/// Every address the host has, IPv4 and IPv6 alike: one IPv6 socket that also
/// takes IPv4 as mapped addresses, whatever the host's own `IPV6_V6ONLY` default.
fn listen(port: u16) -> std::io::Result<tokio::net::TcpListener> {
    let socket = Socket::new(Domain::IPV6, Type::STREAM, Some(Protocol::TCP))?;
    socket.set_only_v6(false)?;
    socket.set_reuse_address(true)?;
    socket.set_nonblocking(true)?;
    socket.bind(&SocketAddr::from((Ipv6Addr::UNSPECIFIED, port)).into())?;
    socket.listen(1024)?;
    tokio::net::TcpListener::from_std(socket.into())
}

fn main() {
    program::exit_with(boot);
}
