//! The dispatcher: the knowledge base's job control plane, as
//! protocol/contract/JOBS.md states it. It boots from the document its `--config`
//! names, signs in as its service account, opens the job queue on the broker
//! within its boot deadline, and then answers the eleven job channels over the
//! gateway's bus. It tells everyone how each job stands on `job:announce`,
//! wakes workers for each pending job it is delivered on `job:queued`, and
//! says that it concluded a job itself on `job:conclude`. It serves
//! `GET /health` and nothing else.
//!
//! The Steward (protocol/contract/STEWARD.md) runs in this process beside it,
//! on a stream of its own. Neither calls the other: the Steward asks for a job
//! over the bus, as anyone does. What ends one ends both.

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
use xynolog_observability::telemetry;
use xynolog_service::health::{Bound, bind_health};
use xynolog_service::program;
use xynolog_service::stopping::told_to_stop;
use xynolog_service::stream::naming;
use xynolog_service_account::service_account;
use xynolog_steward::Steward;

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
    let (tick, look_every) = (settings.tick, settings.retention_sweep);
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
    let channels = COMMANDS.iter().copied().chain(reply_channels_for(&READS));
    let transport = naming(channels, &agent, &http, &timing);
    let mut commands = Vec::new();
    for command in COMMANDS {
        commands.push(transport.frames(command).map_err(|e| e.to_string())?);
    }
    let transport: Arc<dyn Transport> = transport;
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

    let steward = Arc::new(
        Steward::new(
            naming(xynolog_steward::channels(), &agent, &http, &timing),
            tick,
            look_every,
        )
        .map_err(|e| format!("the Steward cannot go by its rules: {e}"))?,
    );
    observe_stewarded(steward.clone());
    let stewarding = tokio::spawn(async move { steward.run().await });

    let serving = bind_health(document.port, health)
        .and_then(Bound::serve)
        .map_err(|e| format!("cannot listen on port {}: {e}", document.port))?;
    xynolog_logging::info(
        "Dispatcher HTTP surface ready",
        json!({ "port": document.port, "paths": ["/health"] }),
    );
    let outcome = tokio::select! {
        () = stopping.cancelled() => Ok(()),
        ended = stewarding => Err(match ended {
            Ok(Ok(())) => "the Steward's stream ended".to_owned(),
            Ok(Err(why)) => format!("the Steward cannot go on: {why}"),
            Err(why) => format!("the Steward ended: {why}"),
        }),
    };
    shutting_down();
    serving.close().await;
    outcome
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

/// `xynolog.steward.resources`, one observation for each rule and outcome,
/// when the process exports.
fn observe_stewarded(steward: Arc<Steward>) {
    let Some(meter) = telemetry::meter() else {
        return;
    };
    meter
        .u64_observable_gauge("xynolog.steward.resources")
        .with_description("Resources that lack what a rule says must hold, by outcome")
        .with_callback(move |observer| {
            for (rule, outcome, count) in steward.counts() {
                observer.observe(
                    count,
                    &[
                        KeyValue::new("job.rule", rule.as_str()),
                        KeyValue::new("job.rule.outcome", outcome.as_str()),
                    ],
                );
            }
        })
        .build();
}

fn health() -> serde_json::Value {
    serde_json::to_value(DispatcherHealth {
        status: DispatcherHealthStatus::Ok,
        queue: DispatcherHealthQueue::Jetstream,
    })
    .expect("the health body serializes")
}
