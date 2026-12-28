//! A job a rule asks for (JOBS.md § `job:ask`), below the bus.

mod support;

use serde_json::{Value, json};
use support::{ALICE, BOB, World, frame, outcome};

const STEWARD: &str = "did:web:example.org:agents:steward";
const ID: &str = "job-0123456789abcdef0123456789abcdef";

fn ask() -> Value {
    json!({
        "jobId": ID, "requester": ALICE, "rule": "resource-text",
        "job": { "jobType": "yield", "resourceId": "res-1", "params": {
            "yields": "anchored-text", "mediaType": "application/pdf",
        } },
    })
}

#[tokio::test(start_paused = true)]
async fn an_ask_is_answered_with_the_job_as_it_stands_whether_the_queue_had_it_or_not() {
    let w = World::new();
    let asked = w.sends(STEWARD, "job:ask", ask()).await.expect("admitted");
    let metadata = &asked["metadata"];
    assert_eq!(
        (&metadata["id"], &metadata["userId"], &metadata["rule"]),
        (&json!(ID), &json!(ALICE), &json!("resource-text")),
        "it is for whom the ask says, and not for who sent it"
    );
    assert_eq!(
        w.sends(STEWARD, "job:ask", ask()).await.expect("answered"),
        asked
    );
    w.takes(BOB, ID, 0).await.expect("answered");
    let again = w.sends(STEWARD, "job:ask", ask()).await.expect("answered");
    assert_eq!(
        (&again["status"], &again["holder"]),
        (&json!("running"), &json!(BOB))
    );
}

#[tokio::test(start_paused = true)]
async fn an_ask_says_whom_the_job_is_for_whoever_sent_it() {
    let w = World::new();
    let unsigned = w.handlers.take_in(frame("job:ask", ask())).await;
    assert_eq!(
        outcome(unsigned).expect("admitted")["metadata"]["userId"],
        ALICE
    );
}
