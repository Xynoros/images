//! The gateway as a process: that it starts, answers and stops, and its being
//! told to stop while it waits for its broker.
//!
//! What it refuses to start with, and everything it answers, is Protocol's
//! suite's.

use serde_json::{Value, json};
use std::time::Duration;
use tokio::process::{Child, Command};
use xynolog::gateway_http::GET_HEALTH;
use xynolog::read_as;
use xynolog::types::HealthResponse;
use xynolog_service::testing::process::{
    exited, healthy, held_port, service, tell_to_stop, while_it_runs, written,
};
use xynolog_service::testing::silent::{Silent, SilentBroker};

const EVERYTHING: [(&str, &str); 3] = [
    ("JWT_SECRET", "a-secret-of-a-test-that-is-long-enough"),
    ("XYNOLOG_OIDC_CLIENT_ID", "xynolog-gateway"),
    ("XYNOLOG_OIDC_CLIENT_SECRET", "s3cret"),
];

/// How long a gateway that is getting somewhere is waited for.
const GETS_THERE_WITHIN: Duration = Duration::from_secs(20);

/// The document of a gateway at `port` whose signal plane is `signal`. It
/// asks its issuer and its Archivist nothing as it starts.
fn document(port: u16, signal: Value) -> Value {
    json!({
        "kb": {"name": "example-kb", "domain": "example.github.io:example-kb"},
        "port": port,
        "publicUrl": format!("http://127.0.0.1:{port}"),
        "identity": {"issuer": "http://127.0.0.1:1", "subjectClaim": "sub"},
        "archivist": {"host": "127.0.0.1", "port": 1},
        "signal": signal,
        "logLevel": "info",
        "logFormat": "json",
        "capacity": {"queuedBytes": 1_073_741_824, "connections": 1024},
    })
}

/// A gateway to be started on `document`. `name` is the test's.
fn started_on(name: &str, document: &Value) -> Command {
    let path = written("gateway", name, &document.to_string());
    service(
        env!("CARGO_BIN_EXE_xynolog-gateway"),
        &["--config", path.to_str().expect("a path")],
        &EVERYTHING,
    )
}

/// A gateway to be started whose broker is at `port`.
fn with_its_broker_at(port: u16, name: &str) -> Command {
    let nats = json!({"type": "nats", "servers": format!("127.0.0.1:{port}")});
    started_on(name, &document(24100, nats))
}

/// Tell a gateway to stop, and have it exit with status 0, having refused
/// nothing. The message of each line it logged is given.
async fn stops(running: Child) -> Vec<String> {
    tell_to_stop(running.id().expect("it is running")).await;
    let ended = exited(running.wait_with_output()).await;
    assert_eq!(ended.status.code(), Some(0), "{}", ended.status);
    assert_eq!(String::from_utf8(ended.stderr).expect("UTF-8"), "");
    let message = |line: &str| {
        let line: Value = serde_json::from_str(line).expect("a line of JSON");
        line["message"].as_str().expect("a message").to_owned()
    };
    let log = String::from_utf8(ended.stdout).expect("UTF-8");
    log.lines().map(message).collect()
}

#[tokio::test]
async fn it_answers_for_its_health_and_told_to_stop_it_exits_0() {
    let port = held_port();
    let mut running = started_on("serves", &document(port, json!({"type": "in-process"})))
        .spawn()
        .expect("it is started");

    let asking = healthy(port, GET_HEALTH.path, |_| true);
    let answered = while_it_runs(&mut running, GETS_THERE_WITHIN, asking).await;
    let health: HealthResponse =
        read_as(answered).unwrap_or_else(|fault| panic!("no health reply: {fault}"));
    assert_eq!(health.status, "operational");

    let said = stops(running).await;
    assert_eq!(
        said[said.len() - 2..],
        ["Shutting down", "Shutdown complete"]
    );
}

#[tokio::test]
async fn told_to_stop_while_it_connects_to_its_broker_it_exits_0() {
    let broker = Silent::new();
    let running = with_its_broker_at(broker.port(), "connects")
        .spawn()
        .expect("it is started");

    let _unanswered = broker.once_dialled().await;
    assert_eq!(stops(running).await, ["Shutting down"]);
}

#[tokio::test]
async fn told_to_stop_while_its_broker_opens_its_tables_it_exits_0() {
    let mut broker = SilentBroker::new().await;
    let running = with_its_broker_at(broker.port(), "opens")
        .spawn()
        .expect("it is started");

    broker.once_asked().await;
    let said = stops(running).await;
    assert_eq!(said, ["Signal Plane driver selected", "Shutting down"]);
}
