//! The vocabulary a job is admitted by, read from the Archivist over the bus:
//! what it answers, the failure it answers with, and a read nobody answers.

use serde_json::json;
use std::sync::Arc;
use xynolog::bus::{Bus, reply_channels_for};
use xynolog::testing::{FaultAction, FaultyTransport};
use xynolog::timing::ClientTiming;
use xynolog::types::CommandErrorCode;
use xynolog_dispatcher_handlers::admission::{Refusal, Vocabulary};
use xynolog_dispatcher_handlers::vocabulary::{BusReads, READS};

/// An Archivist that meets `schedule`, over a stream that names the replies
/// to the two reads and nothing else, and the reads of it.
fn archivist(schedule: Vec<FaultAction>) -> (FaultyTransport, BusReads) {
    let wire = FaultyTransport::new(&reply_channels_for(&READS), schedule);
    let bus = Bus::new(Arc::new(wire.clone()), ClientTiming::default());
    (wire, BusReads::new(bus))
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
        READS[0],
        [Some(json!({ "entityTypes": ["Person", "Place"] }))],
    );
    wire.queue_reply(READS[1], [Some(json!({ "tagSchemas": [irac] }))]);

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
    wire.queue_reply(READS[0], [Some(json!({ "entityTypes": [] }))]);
    let asked = tokio::time::Instant::now();

    let refusal = reads.entity_types().await.expect_err("nobody answers");

    assert_eq!(asked.elapsed(), ClientTiming::default().bus_request_timeout);
    assert_eq!(refusal.code, None);
    let awaited = reply_channels_for(&READS[..1])[0];
    assert!(
        refusal.message.contains(awaited),
        "it says what did not come: {}",
        refusal.message
    );
}
