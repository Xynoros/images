//! The dispatcher: the knowledge base's job control plane, as
//! protocol/contract/JOBS.md states it. It boots from the document its `--config`
//! names, signs in as its service account, opens the job queue on the broker
//! within its boot deadline, and then answers the twelve job channels over the
//! gateway's bus. It has the Archivist record what becomes of each job, and
//! tells everyone how each stands on `job:announce`. It serves `GET /health`
//! and nothing else.
//!
//! The Steward (protocol/contract/STEWARD.md) runs in this process beside it,
//! on a stream of its own. Neither calls the other: the Steward asks for a job
//! over the bus, as anyone does. What ends one ends both.

#![forbid(unsafe_code)]

use opentelemetry::KeyValue;
use serde_json::json;
use std::sync::Arc;
use std::time::Duration;
use xynolog::bus::{Bus, reply_channels_for};
use xynolog::identity::kb_did;
use xynolog::timing::{ClientTiming, JOB_CLAIM_TIMEOUT, TransportTiming};
use xynolog::transport::Transport;
use xynolog::types::{
    DispatcherConfig, DispatcherHealth, DispatcherHealthQueue, DispatcherHealthStatus,
};
use xynolog_core::config::{self, Document};
use xynolog_dispatcher_handlers::archivist::{ASKED, ArchivistOnTheBus};
use xynolog_dispatcher_handlers::handlers::{COMMANDS, Handlers};
use xynolog_dispatcher_handlers::line::{Line, Times};
use xynolog_dispatcher_handlers::on_the_bus::{announce_each, answer_each};
use xynolog_dispatcher_handlers::queue::JobQueue;
use xynolog_dispatcher_handlers::turns::Turns;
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

/// How long before whoever asked gives up, the shortest wait of any, they are
/// answered.
const ANSWERED_BEFORE: Duration = Duration::from_secs(1);
/// How long before that the Archivist is given up on, so that what the line
/// says of it is the answer.
const GIVEN_UP_BEFORE: Duration = Duration::from_secs(2);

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
        ack_wait: Duration::from_millis(document.timing.ack_wait_ms),
        retention: Duration::from_millis(document.timing.retention_ms),
        retention_sweep: Duration::from_millis(document.timing.retention_sweep_ms),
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
    let deadline = Duration::from_millis(document.timing.boot_deadline_ms);
    let look_every = settings.retention_sweep;
    let connecting = JetStreamQueue::connect(settings, tell);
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
    observe_queue_size(queue.clone());

    // The stream names what this service answers and the replies it awaits,
    // and nothing else: it is not sent every other client's replies.
    let channels = COMMANDS.iter().copied().chain(reply_channels_for(&ASKED));
    let transport = naming(channels, &agent, &http, &timing);
    let mut commands = Vec::new();
    for command in COMMANDS {
        commands.push(transport.frames(command).map_err(|e| e.to_string())?);
    }
    let transport: Arc<dyn Transport> = transport;
    let largest_message = xynolog_core::spec::spec().largest_message;
    let archivist = Arc::new(ArchivistOnTheBus::new(Bus::new(
        transport.clone(),
        ClientTiming::default(),
    )));
    let (in_line, asked) = tokio::sync::mpsc::unbounded_channel();
    let times = Times {
        waited_for: JOB_CLAIM_TIMEOUT - GIVEN_UP_BEFORE,
        progress_every: Duration::from_millis(document.timing.progress_write_interval_ms),
    };
    let line = tokio::spawn(Line::new(queue.clone(), archivist.clone(), times).run(asked));
    let handlers = Arc::new(Handlers::new(
        queue,
        archivist,
        in_line,
        JOB_CLAIM_TIMEOUT - ANSWERED_BEFORE,
        largest_message,
    ));

    tokio::spawn(announce_each(
        transport.clone(),
        announcements,
        largest_message,
    ));
    tokio::spawn(answer_each(transport, commands, handlers));
    xynolog_logging::info("Dispatcher serving", json!({ "channels": COMMANDS.len() }));

    let steward = Arc::new(
        Steward::new(
            naming(xynolog_steward::channels(), &agent, &http, &timing),
            Duration::from_millis(document.timing.ask_again_ms),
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
        ended = line => Err(match ended {
            Ok(()) => "no job can be changed any more".to_owned(),
            Err(why) => format!("what changes the jobs ended: {why}"),
        }),
    };
    shutting_down();
    serving.close().await;
    outcome
}

/// `xynolog.job.queue.size`, one observation per status, when the process
/// exports: of the jobs as the queue knows them then.
fn observe_queue_size(queue: Arc<JetStreamQueue>) {
    let Some(meter) = telemetry::meter() else {
        return;
    };
    meter
        .u64_observable_gauge("xynolog.job.queue.size")
        .with_description("Job queue size by status")
        .with_callback(move |observer| {
            let stats = queue.turns(Turns::stats);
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
