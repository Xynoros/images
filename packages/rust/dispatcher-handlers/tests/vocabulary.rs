//! What the dispatcher asks the Archivist over the bus: the vocabulary a job is
//! admitted by, and that it append what becomes of a job. For each, what it
//! answers, the failure it answers with, and that nobody answers.

use serde_json::json;
use std::sync::Arc;
use std::time::Duration;
use tokio::time::Instant;
use xynolog::bus::{Bus, reply_channels_for};
use xynolog::testing::as_id;
use xynolog::testing::{FaultAction, FaultyTransport};
use xynolog::timing::ClientTiming;
use xynolog::types::{CommandErrorCode, JobAppendCommand};
use xynolog_dispatcher_handlers::archivist::{ASKED, Archivist, ArchivistOnTheBus, Unrecorded};
use xynolog_dispatcher_handlers::refusal::Refusal;

/// An Archivist that meets `schedule`, over a stream that names the replies
/// to what the dispatcher asks and nothing else.
fn archivist(schedule: Vec<FaultAction>) -> (FaultyTransport, ArchivistOnTheBus) {
    let wire = FaultyTransport::new(&reply_channels_for(&ASKED), schedule);
    let bus = Bus::new(Arc::new(wire.clone()), ClientTiming::default());
    (wire, ArchivistOnTheBus::new(bus))
}

#[tokio::test]
async fn the_vocabulary_is_what_the_archivist_answers() {
    let (wire, reads) = archivist(Vec::new());
    let irac = json!({
        "id": "irac", "name": "IRAC", "description": "Issue, rule, application, conclusion",
        "domain": "legal",
        "tags": [{ "name": "Issue", "description": "The question", "examples": ["Whether"] }],
    });
    wire.queue_reply(
        ASKED[0],
        [Some(json!({ "entityTypes": ["Person", "Place"] }))],
    );
    wire.queue_reply(ASKED[1], [Some(json!({ "tagSchemas": [irac] }))]);

    assert_eq!(
        reads.entity_types().await,
        Ok(vec!["Person".to_owned(), "Place".to_owned()])
    );
    let schemas = reads.tag_schemas().await.expect("it is answered");
    assert_eq!(json!(schemas), json!([irac]));
}

#[tokio::test]
async fn a_failure_the_archivist_answers_with_is_the_refusal_and_keeps_its_code() {
    let (wire, reads) = archivist(Vec::new());
    wire.refuse_when(|_, _| {
        Some(json!({ "message": "The record is being read", "code": "peer-unavailable" }))
    });

    let refusal = Refusal {
        message: "The record is being read".to_owned(),
        code: Some(CommandErrorCode::PeerUnavailable),
    };
    assert_eq!(reads.entity_types().await, Err(refusal.clone()));
    assert_eq!(reads.tag_schemas().await, Err(refusal));
}

/// Only this side knows that nobody answered, so no code says why.
#[tokio::test(start_paused = true)]
async fn a_read_nobody_answers_is_refused_in_the_time_a_request_has_and_states_no_code() {
    // It is answered, and the wire loses the answer.
    let (wire, reads) = archivist(vec![FaultAction::DropReply]);
    wire.queue_reply(ASKED[0], [Some(json!({ "entityTypes": [] }))]);
    let asked = Instant::now();

    let refusal = reads.entity_types().await.expect_err("nobody answers");

    assert_eq!(asked.elapsed(), ClientTiming::default().bus_request_timeout);
    assert_eq!(refusal.code, None);
    let awaited = reply_channels_for(&ASKED[..1])[0];
    assert!(
        refusal.message.contains(awaited),
        "it says what did not come: {}",
        refusal.message
    );
}

const WITHIN: Duration = Duration::from_secs(3);

/// Only asks how a job stands.
fn asking() -> JobAppendCommand {
    JobAppendCommand::new(as_id("res-1"), as_id("job-1"), 0)
}

#[tokio::test]
async fn how_a_job_stands_by_the_log_is_what_the_archivist_answers() {
    let (wire, archivist) = archivist(Vec::new());
    let response = json!({ "count": 2, "events": [], "made": { "annotations": 3 } });
    wire.queue_reply(ASKED[2], [Some(response.clone())]);
    let answer = archivist.append(&asking(), WITHIN).await;
    assert_eq!(json!(answer.expect("it answers")), response);
}

#[tokio::test]
async fn that_the_archivist_holds_no_such_resource_is_told_from_every_other_failure() {
    for (code, why) in [
        (
            "not-found",
            Unrecorded::NoSuchResource as fn(String) -> Unrecorded,
        ),
        ("peer-unavailable", Unrecorded::Refused),
    ] {
        let (wire, archivist) = archivist(Vec::new());
        wire.refuse_when(move |_, _| Some(json!({ "message": "It says why", "code": code })));
        assert_eq!(
            archivist.append(&asking(), WITHIN).await,
            Err(why("It says why".to_owned()))
        );
    }
}

#[tokio::test(start_paused = true)]
async fn an_append_nobody_answers_is_waited_for_no_longer_than_that() {
    let (wire, archivist) = archivist(vec![FaultAction::DropReply]);
    wire.queue_reply(ASKED[2], [Some(json!({ "count": 0, "events": [] }))]);
    let asked = Instant::now();
    assert_eq!(
        archivist.append(&asking(), WITHIN).await,
        Err(Unrecorded::NoAnswer)
    );
    assert_eq!(asked.elapsed(), WITHIN);
}
