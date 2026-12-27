//! The dispatcher: the knowledge base's job control plane, as
//! protocol/contract/JOBS.md states it. It boots from the document its `--config`
//! names, signs in as its service account, opens the job queue on the broker
//! within its boot deadline, and then answers the ten job channels over the
//! gateway's bus. It tells everyone how each job stands on `job:announce`,
//! wakes workers for each pending job it is delivered on `job:queued`, and
//! says that it concluded a job itself on `job:conclude`. It serves
//! `GET /health` and nothing else.

#![forbid(unsafe_code)]

use opentelemetry::KeyValue;
use serde_json::json;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use xynolog::bus::{Bus, reply_channels_for};
use xynolog::identity::kb_did;
use xynolog::timing::{ClientTiming, TransportTiming};
use xynolog::transport::Transport;
use xynolog::types::{
    DispatcherConfig, DispatcherHealth, DispatcherHealthQueue, DispatcherHealthStatus,
};
use xynolog_core::config::{self, Document};
use xynolog_dispatcher_handlers::handlers::{COMMANDS, Handlers};
use xynolog_dispatcher_handlers::on_the_bus::{announce_each, answer_each, notify_each};
use xynolog_dispatcher_handlers::queue::{JobQueue, Stats};
use xynolog_dispatcher_handlers::vocabulary::{BusReads, READS};
use xynolog_dispatcher_jetstream::{JetStreamQueue, Settings};
use xynolog_http_transport::agent::AgentToken;
use xynolog_http_transport::service_account::{Credential, SecretCredential, ServiceToken};
use xynolog_http_transport::transport::{HttpTransport, HttpTransportConfig};
use xynolog_observability::telemetry;
use xynolog_service::health::{Bound, bind_health};
use xynolog_service::program;
use xynolog_service::stopping::told_to_stop;
use xynolog_service_account::service_account;

#[global_allocator]
static ALLOCATOR: tikv_jemallocator::Jemalloc = tikv_jemallocator::Jemalloc;

const DOCUMENT: Document = Document {
    service: "dispatcher",
    schema: "DispatcherConfig",
};

const RESTART_HINT: &str = "Exiting so the container restart policy can retry — it is normal for a dependency to be slow when every service restarts at once.";

fn main() {
    program::exit_with(boot);
}

fn boot() -> Result<i32, String> {
    let path =
        config::path_from_args(std::env::args().skip(1), &DOCUMENT).map_err(|e| e.to_string())?;
    let document: DispatcherConfig = config::read(&path, &DOCUMENT).map_err(|e| e.to_string())?;
    let (client_id, client_secret) = service_account(&DOCUMENT).map_err(|e| e.to_string())?;
    let secret = |field: &str, name: &Option<String>| {
        name.as_deref()
            .map(|name| config::from_environment(field, name))
            .transpose()
            .map_err(|e| e.to_string())
    };
    let settings = Settings {
        servers: document.queue.servers.clone(),
        user: secret("/queue/userEnv", &document.queue.user_env)?,
        password: secret("/queue/passwordEnv", &document.queue.password_env)?,
        tick: Duration::from_millis(document.timing.tick_ms),
        stale_running: Duration::from_millis(document.timing.stale_running_ms),
        ack_wait: Duration::from_millis(document.timing.ack_wait_ms),
        retention: Duration::from_millis(document.timing.retention_ms),
        retention_sweep: Duration::from_millis(document.timing.retention_sweep_ms),
        progress_write_interval: Duration::from_millis(document.timing.progress_write_interval_ms),
    };
    xynolog_logging::initialize(document.log_level, document.log_format);
    let kb = kb_did(&document.kb.domain).map_err(|e| e.to_string())?;
    let credential = SecretCredential {
        issuer: document.identity.issuer.clone(),
        client_id,
        client_secret,
    };
    let serving = serve(document, settings, credential);
    program::run(DOCUMENT.service, Some(&kb), serving).map(|()| 0)
}

fn shutting_down() {
    xynolog_logging::info("Shutting down", json!({ "component": "dispatcher" }));
}

async fn serve(
    document: DispatcherConfig,
    settings: Settings,
    credential: SecretCredential,
) -> Result<(), String> {
    let stopping = told_to_stop().map_err(|e| e.to_string())?;
    let http = program::http_client()?;
    let timing = TransportTiming::default();
    let service = Arc::new(ServiceToken::new(
        Credential::Secret(credential),
        http.clone(),
        &timing,
    ));
    let signing_in =
        AgentToken::sign_in(&document.gateway_url, service, http.clone(), &timing, None);
    let Some(signed_in) = stopping.run_until_cancelled(signing_in).await else {
        shutting_down();
        return Ok(());
    };
    let agent = signed_in.map_err(|e| format!("cannot sign in: {e}"))?;
    xynolog_logging::info("Authenticated", json!({ "component": "dispatcher" }));

    let (tell, announcements) = tokio::sync::mpsc::unbounded_channel();
    let (notify, notices) = tokio::sync::mpsc::unbounded_channel();
    let deadline = Duration::from_millis(document.timing.boot_deadline_ms);
    let tick = settings.tick;
    let connecting = JetStreamQueue::connect(settings, tell, notify);
    let connecting = tokio::time::timeout(deadline, connecting);
    let Some(connected) = stopping.run_until_cancelled(connecting).await else {
        shutting_down();
        return Ok(());
    };
    let queue = connected
        .map_err(|_| {
            format!(
                "Job queue did not become available within {}s. {RESTART_HINT}",
                deadline.as_millis() as f64 / 1000.0
            )
        })?
        .map_err(|e| e.to_string())?;
    let queue = Arc::new(queue);
    observe_queue_size(queue.clone(), tick);

    // The stream names what this service answers and the replies it awaits,
    // and nothing else: it is not sent every other client's replies.
    let channels: Vec<String> = COMMANDS
        .iter()
        .copied()
        .chain(reply_channels_for(&READS))
        .map(str::to_owned)
        .collect();
    let transport = HttpTransport::new(HttpTransportConfig {
        base_url: agent.gateway().to_owned(),
        token: agent.token(),
        refresher: Some(agent.clone()),
        channels,
        http,
        timing,
        random: None,
    });
    let mut commands = Vec::new();
    for command in COMMANDS {
        commands.push(transport.frames(command).map_err(|e| e.to_string())?);
    }
    let transport: Arc<dyn Transport> = Arc::new(transport);
    let largest_message = xynolog_core::spec::spec().largest_message;
    let handlers = Arc::new(Handlers::new(
        queue.clone(),
        Arc::new(BusReads::new(Bus::new(
            transport.clone(),
            ClientTiming::default(),
        ))),
        largest_message,
    ));

    tokio::spawn(announce_each(
        transport.clone(),
        announcements,
        largest_message,
    ));
    tokio::spawn(notify_each(transport.clone(), notices));
    tokio::spawn(answer_each(transport, commands, handlers));
    xynolog_logging::info("Dispatcher serving", json!({ "channels": COMMANDS.len() }));

    let serving = bind_health(document.port, health)
        .and_then(Bound::serve)
        .map_err(|e| format!("cannot listen on port {}: {e}", document.port))?;
    xynolog_logging::info(
        "Dispatcher HTTP surface ready",
        json!({ "port": document.port, "paths": ["/health"] }),
    );
    stopping.cancelled().await;
    shutting_down();
    serving.close().await;
    Ok(())
}

/// `xynolog.job.queue.size`, one observation per status, when the process
/// exports. The export reads the last count, taken every tick.
fn observe_queue_size(queue: Arc<JetStreamQueue>, every: Duration) {
    let Some(meter) = telemetry::meter() else {
        return;
    };
    let latest: Arc<Mutex<Option<Stats>>> = Arc::new(Mutex::new(None));
    let observed = latest.clone();
    meter
        .u64_observable_gauge("xynolog.job.queue.size")
        .with_description("Job queue size by status")
        .with_callback(move |observer| {
            let Some(stats) = *observed.lock().unwrap_or_else(|p| p.into_inner()) else {
                return;
            };
            for (status, count) in [
                ("pending", stats.pending),
                ("running", stats.running),
                ("complete", stats.complete),
                ("failed", stats.failed),
                ("cancelled", stats.cancelled),
            ] {
                observer.observe(count, &[KeyValue::new("job.status", status)]);
            }
        })
        .build();
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(every);
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            interval.tick().await;
            match queue.stats().await {
                Ok(stats) => *latest.lock().unwrap_or_else(|p| p.into_inner()) = Some(stats),
                Err(error) => xynolog_logging::warn(
                    "Job queue not counted",
                    json!({ "component": "dispatcher", "error": error.0 }),
                ),
            }
        }
    });
}

fn health() -> serde_json::Value {
    serde_json::to_value(DispatcherHealth {
        status: DispatcherHealthStatus::Ok,
        queue: DispatcherHealthQueue::Jetstream,
    })
    .expect("the health body serializes")
}
