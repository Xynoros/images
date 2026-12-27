//! A job a rule asked for, below the bus (protocol/contract/JOBS.md
//! § `job:ask`, § `job:assign`, § `job:conclude`): an ask said twice is one
//! job, and what is said of the job says which rule asked for it.

mod support;

use serde_json::{Value, json};
use support::handled;
use xynolog::types::Job;

const ALICE: &str = "did:web:example.org:users:alice";
const JOB: &str = "job-0123456789abcdef0123456789abcdef";

fn ask() -> Value {
    json!({
        "jobId": JOB, "requester": ALICE, "rule": "resource-text",
        "_userId": "did:web:example.org:users:the-steward", "_roles": ["xynolog-service"],
        "job": {
            "jobType": "yield", "resourceId": "res-1",
            "params": { "yields": "anchored-text", "mediaType": "application/pdf" },
        },
    })
}

/// The job that ask makes, waiting.
fn waiting() -> Job {
    serde_json::from_value(json!({
        "status": "pending",
        "metadata": {
            "id": JOB, "type": "yield", "userId": ALICE, "rule": "resource-text",
            "created": "2026-10-07T00:00:00.000Z", "revision": 1, "retryCount": 0, "maxRetries": 1,
        },
        "params": {
            "resourceId": "res-1", "yields": "anchored-text", "mediaType": "application/pdf",
        },
    }))
    .expect("a job")
}

async fn said(held: Vec<Job>, channel: &str, payload: Value) -> Vec<(&'static str, Value)> {
    let (replies, _) = handled(Ok(held), channel, payload).await;
    replies
        .into_iter()
        .map(|reply| (reply.channel, Value::Object(reply.payload)))
        .collect()
}

#[tokio::test]
async fn an_ask_is_answered_alike_whether_the_queue_had_the_job_or_not() {
    let had = [("job:ask-ok", json!({ "response": { "jobId": JOB } }))];
    assert_eq!(said(vec![], "job:ask", ask()).await, had);
    assert_eq!(said(vec![waiting()], "job:ask", ask()).await, had);
}

#[tokio::test]
async fn an_ask_that_is_refused_is_answered_on_its_own_channel() {
    let mut of_none = ask();
    of_none["job"]
        .as_object_mut()
        .expect("an object")
        .remove("resourceId");
    let replies = said(vec![], "job:ask", of_none).await;
    let [(channel, refusal)] = &replies[..] else {
        panic!("one answer: {replies:?}");
    };
    assert_eq!(*channel, "job:ask-failed");
    assert!(refusal["message"].is_string(), "{refusal}");
}

#[tokio::test]
async fn the_record_of_who_has_the_job_says_what_it_yields_and_which_rule_asked() {
    let claim = json!({
        "accepts": [{
            "jobType": "yield",
            "params": { "yields": "anchored-text", "mediaType": "application/pdf" },
        }],
        "_roles": ["xynolog-worker"], "_userId": "did:web:example.org:users:a-worker",
    });
    let replies = said(vec![waiting()], "job:claim", claim).await;
    assert_eq!(
        replies[1],
        (
            "job:assign",
            json!({
                "jobId": JOB, "jobType": "yield", "yields": "anchored-text", "resourceId": "res-1",
                "holder": "did:web:example.org:users:a-worker", "requester": ALICE,
                "rule": "resource-text",
            })
        )
    );
}

#[tokio::test]
async fn that_the_job_is_cancelled_says_which_rule_asked() {
    let cancel = json!({ "jobId": JOB, "_userId": ALICE });
    let replies = said(vec![waiting()], "job:cancel-requested", cancel).await;
    assert_eq!(replies[1].0, "job:conclude");
    assert_eq!(replies[1].1["rule"], "resource-text");
    assert_eq!(replies[1].1["requester"], ALICE);
}
