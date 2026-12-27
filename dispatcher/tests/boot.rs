//! The Dispatcher as a process: the order it starts in, as far as it goes
//! with no broker, and its being told to stop at each point of that. It reads
//! everything it is started with before it dials anything, signs in, and only
//! then reaches for its broker.
//!
//! How a document that is not the schema's is refused is `xynolog-core`'s
//! `config::read`, held by its own tests. A start that has its broker, and
//! what is done after it, is Protocol's suite's.

use serde_json::{Value, json};
use std::time::Duration;
use tokio::process::{Child, Command};
use xynolog::service_texts::{
    service_environment_boot_refusals_refusals_no_service_account,
    service_environment_boot_refusals_refusals_unnamed,
    service_environment_boot_refusals_refusals_unset,
};
use xynolog_service::testing::process::{
    self, NO_THREADS, exited, said, service, tell_to_stop, while_it_runs,
};
use xynolog_service::testing::silent::{Silent, SilentBroker};
use xynolog_service::testing::stand_in::{KnowledgeBase, StoodIn, Store};

const ACCOUNT: [(&str, &str); 2] = [
    ("XYNOLOG_OIDC_CLIENT_ID", "xynolog-dispatcher"),
    ("XYNOLOG_OIDC_CLIENT_SECRET", "s3cret"),
];
const USER: (&str, &str) = ("NATS_USER", "dispatcher");
const PASSWORD: (&str, &str) = ("NATS_PASSWORD", "n4ts");
const EVERYTHING: [(&str, &str); 4] = [ACCOUNT[0], ACCOUNT[1], USER, PASSWORD];

/// The domain of the knowledge base the document names.
const NAMED: &str = "example.github.io:example-kb";

/// How long a Dispatcher that is getting somewhere is waited for.
const GETS_THERE_WITHIN: Duration = Duration::from_secs(20);

/// The document of a Dispatcher whose issuer, gateway and broker are at these
/// addresses.
fn document(issuer: &str, gateway: &str, broker: u16) -> Value {
    json!({
        "kb": {"name": "example-kb", "domain": NAMED},
        "gatewayUrl": gateway,
        "identity": {"issuer": issuer},
        "queue": {
            "servers": format!("127.0.0.1:{broker}"),
            "userEnv": USER.0,
            "passwordEnv": PASSWORD.0,
        },
        "port": 24101,
        "timing": {
            "tickMs": 60_000,
            "staleRunningMs": 1_800_000,
            "ackWaitMs": 30_000,
            "retentionMs": 86_400_000,
            "retentionSweepMs": 3_600_000,
            "progressWriteIntervalMs": 5_000,
            "bootDeadlineMs": 60_000,
        },
        "logLevel": "warn",
        "logFormat": "simple",
    })
}

/// The document of a Dispatcher whose every address is `nowhere`'s.
fn all_at(nowhere: &Silent) -> Value {
    let address = format!("http://127.0.0.1:{}", nowhere.port());
    document(&address, &address, nowhere.port())
}

/// A Dispatcher to be started with `arguments`, and nothing in its
/// environment but `environment`.
fn dispatcher(arguments: &[&str], environment: &[(&str, &str)]) -> Command {
    service(
        env!("CARGO_BIN_EXE_xynolog-dispatcher"),
        arguments,
        environment,
    )
}

/// A Dispatcher to be started on `document` with `environment`. `name` is the
/// test's.
fn started_on(name: &str, document: &Value, environment: &[(&str, &str)]) -> Command {
    let path = process::written("dispatcher", name, &document.to_string());
    dispatcher(&["--config", path.to_str().expect("a path")], environment)
}

/// Tell a Dispatcher to stop, and have it exit with status 0, having refused
/// nothing.
async fn stops(running: Child) {
    tell_to_stop(running.id().expect("it is running")).await;
    let ended = exited(running.wait_with_output()).await;
    assert_eq!(ended.status.code(), Some(0), "{}", ended.status);
    assert_eq!(String::from_utf8(ended.stderr).expect("UTF-8"), "");
}

/// What a Dispatcher is started against that signs in there. It has no store.
async fn stood_in() -> StoodIn {
    let itself = KnowledgeBase::as_domain(NAMED);
    StoodIn::new("dispatcher", itself, Store::refusing("store")).await
}

#[tokio::test]
async fn it_reads_its_document_then_its_account_then_its_broker_s_and_dials_nothing_it_refuses() {
    let nowhere = Silent::new();
    let whole = all_at(&nowhere);
    let account = |missing: &str| {
        service_environment_boot_refusals_refusals_no_service_account(missing, "dispatcher")
    };
    let unset = service_environment_boot_refusals_refusals_unset;
    let both = "XYNOLOG_OIDC_CLIENT_ID and XYNOLOG_OIDC_CLIENT_SECRET";

    let unnamed = service_environment_boot_refusals_refusals_unnamed("dispatcher");
    assert_eq!(process::refused(dispatcher(&[], &[])).await, said(&unnamed));
    for (environment, refusal) in [
        (&[][..], account(both)),
        (&EVERYTHING[..2], unset("/queue/userEnv", USER.0)),
        (&EVERYTHING[..3], unset("/queue/passwordEnv", PASSWORD.0)),
    ] {
        let started = started_on("refused", &whole, environment);
        assert_eq!(process::refused(started).await, said(&refusal));
    }
    assert!(nowhere.dialled().is_none());
}

#[tokio::test]
async fn how_many_threads_it_runs_is_no_variable_s_to_say() {
    let issuer = Silent::new();
    let mut running = started_on("threads", &all_at(&issuer), &EVERYTHING)
        .env(NO_THREADS.0, NO_THREADS.1)
        .spawn()
        .expect("it is started");

    while_it_runs(&mut running, GETS_THERE_WITHIN, issuer.once_dialled()).await;
}

#[tokio::test]
async fn it_signs_in_before_it_dials_its_broker_and_told_to_stop_meanwhile_it_exits_0() {
    let (issuer, elsewhere) = (Silent::new(), Silent::new());
    let address = |silent: &Silent| format!("http://127.0.0.1:{}", silent.port());
    let document = document(&address(&issuer), &address(&elsewhere), elsewhere.port());
    let running = started_on("signs-in", &document, &EVERYTHING)
        .spawn()
        .expect("it is started");

    let _unanswered = issuer.once_dialled().await;
    stops(running).await;
    assert!(elsewhere.dialled().is_none());
}

#[tokio::test]
async fn told_to_stop_while_it_connects_to_its_broker_it_exits_0() {
    let (there, broker) = (stood_in().await, Silent::new());
    let document = document(&there.issuer(), &there.gateway(), broker.port());
    let running = there.start(started_on("connects", &document, &EVERYTHING));

    let _unanswered = broker.once_dialled().await;
    stops(running).await;
    assert_eq!(there.done().await, ["signed in"]);
}

#[tokio::test]
async fn told_to_stop_while_its_broker_opens_its_queue_it_exits_0() {
    let (there, mut broker) = (stood_in().await, SilentBroker::new().await);
    let document = document(&there.issuer(), &there.gateway(), broker.port());
    let running = there.start(started_on("opens", &document, &EVERYTHING));

    broker.once_asked().await;
    stops(running).await;
    // Told to stop, it has opened no stream: no command reached it.
    assert_eq!(there.done().await, ["signed in"]);
}
