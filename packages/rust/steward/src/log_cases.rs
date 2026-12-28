//! What a resource's log can hold that is none of the Steward's business, and
//! what it does about a line that is, and does not read.
//!
//! A log is older than the software that reads it: it keeps the ends of jobs
//! of kinds there are no more, and results in shapes nothing writes now. Those
//! are other people's jobs, and the Steward goes by the rule's own
//! (STEWARD.md § What it does about what is lacking).

use crate::job_id::job_id;
use crate::steward::{Outcome, Steward, channels};
use serde_json::{Map, Value, json};
use std::sync::Arc;
use std::time::Duration;
use xynolog::channels::{
    BrowseEventsRequested, BrowseResourcesRequested, Channel, JobAsk, JobAssigned, JobCancelled,
    JobCompleted, JobFailed, JobListRequested, YieldCreated,
};
use xynolog::testing::faulty_transport::FaultyTransport;
use xynolog::types::{
    AnchoredTextJobDone, AnchoredTextJobDoneAnchoredText, FailureClass, JobAttempt,
    JobCompletedPayload, JobFailedPayload, JobId, JobType, ResourceId, UserId,
};

const RESOURCE: &str = "a-scan";
const CHECKSUM: &str = "c0ffee";
const NEVER: Duration = Duration::from_secs(24 * 60 * 60);
const TICK: Duration = Duration::from_secs(5);

/// The id of the rule's `number`th job for the text of what the scan holds.
fn own(number: u64) -> JobId {
    let resource = ResourceId::new(RESOURCE).expect("a resource's id");
    job_id("resource-text", &resource, CHECKSUM, number)
}

/// An event of the scan's log, the `sequence`th.
fn line(sequence: u64, kind: &str, payload: Value) -> Value {
    let person = json!({ "@type": "Person", "@id": "did:web:example.com:users:ada" });
    json!({
        "id": format!("event-{sequence}"),
        "type": kind,
        "timestamp": "2026-01-05T10:00:00.000Z",
        "userId": person["@id"],
        "resourceId": RESOURCE,
        "version": 1,
        "payload": payload,
        "metadata": { "sequenceNumber": sequence },
        "agent": person,
    })
}

/// Lines that nothing writes any more, of jobs that were not the rule's.
fn old_lines() -> Vec<Value> {
    vec![
        line(
            2,
            JobAssigned::NAME,
            json!({ "jobId": "old-1", "jobType": "reference-annotation" }),
        ),
        line(
            3,
            JobCompleted::NAME,
            json!({
                "jobId": "old-1",
                "jobType": "reference-annotation",
                "result": { "kind": "reference-annotation", "totalFound": 7, "totalEmitted": 6, "errors": 1 },
            }),
        ),
        line(
            4,
            JobCompleted::NAME,
            json!({ "jobId": "old-2", "jobType": "yield", "result": { "kind": "generation" } }),
        ),
        line(
            5,
            JobFailed::NAME,
            json!({ "jobId": "old-3", "jobType": "reference-annotation", "error": "it stopped" }),
        ),
        line(
            6,
            JobFailed::NAME,
            json!({ "jobId": "an id of long ago", "jobType": "tag", "error": 5, "willRetry": "no" }),
        ),
        line(
            7,
            JobCancelled::NAME,
            json!({ "jobId": "old-4", "jobType": "mark", "requester": "did:web:example.com:users:ada" }),
        ),
    ]
}

/// The job that `asked` asks for, which waits for somebody.
fn waiting(asked: &Map<String, Value>) -> Value {
    let job = &asked["job"];
    json!({
        "status": "pending",
        "metadata": {
            "id": asked["jobId"],
            "type": job["jobType"],
            "userId": asked["requester"],
            "rule": asked["rule"],
            "created": "2026-01-05T10:00:00.000Z",
            "revision": 1,
            "retryCount": 0,
            "maxRetries": 1,
        },
        "params": { "resourceId": job["resourceId"], "yields": job["params"]["yields"] },
    })
}

/// What a Steward did about a scan that has no text, and whose log holds
/// `lines` after its first: the jobs it asked for, and how many resources it
/// has found so.
async fn done_about(lines: Vec<Value>) -> (Vec<Value>, Vec<(Outcome, u64)>) {
    let person = json!({ "@type": "Person", "@id": "did:web:example.com:users:ada" });
    let made = json!({
        "name": "A scan",
        "format": "application/pdf",
        "contentChecksum": CHECKSUM,
        "generator": person,
        "creator": person,
        "wasAttributedTo": person,
    });
    let first = line(1, YieldCreated::NAME, made);
    let answered = move |operation: &str, asked: &Map<String, Value>| {
        Ok(Some(match operation {
            JobListRequested::NAME => json!({ "jobs": [], "total": 0, "limit": 200 }),
            BrowseResourcesRequested::NAME => json!({
                "resources": [{
                    "@context": "https://schema.org/",
                    "@id": RESOURCE,
                    "name": "A scan",
                    "representations": [{
                        "mediaType": "application/pdf", "checksum": CHECKSUM, "rel": "display",
                    }],
                }],
                "total": 1, "offset": 0, "limit": 200,
            }),
            BrowseEventsRequested::NAME => {
                let events: Vec<&Value> = match asked.get("type") {
                    None => vec![&first],
                    Some(kind) => lines.iter().filter(|line| line["type"] == *kind).collect(),
                };
                json!({ "events": events, "total": events.len(), "resourceId": RESOURCE })
            }
            JobAsk::NAME => waiting(asked),
            other => return Err(format!("nothing is asked on {other}")),
        }))
    };
    let named = channels();
    let named: Vec<&str> = named.iter().map(String::as_str).collect();
    let transport = FaultyTransport::answering(&named, Vec::new(), answered);
    let steward = Steward::new(Arc::new(transport.clone()), TICK, NEVER).expect("a Steward");
    let steward = Arc::new(steward);
    let running = tokio::spawn({
        let steward = steward.clone();
        async move { steward.run().await }
    });
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert!(!running.is_finished(), "the Steward goes on");
    running.abort();
    let asked = transport.emitted().into_iter().map(|sent| sent.bus_frame);
    let asked = asked.filter(|frame| frame.channel == JobAsk::NAME);
    let asked = asked.map(|frame| frame.payload["jobId"].clone()).collect();
    let counts = steward.counts().into_iter();
    let counts = counts.filter(|(_, _, count)| *count > 0);
    (
        asked,
        counts.map(|(_, found, count)| (found, count)).collect(),
    )
}

/// The first attempt at a job.
const FIRST: JobAttempt = JobAttempt(1);

fn holder() -> UserId {
    let id = "did:web:example.com:agents:xynolog-worker";
    UserId::new(id).expect("a user's id")
}

/// The end of the first attempt at the rule's first job, which failed.
fn failed(error: &str, will_retry: bool) -> JobFailedPayload {
    JobFailedPayload::new(own(1), JobType::Yield, FIRST, holder(), error, will_retry)
}

fn of_the_wire(payload: impl serde::Serialize) -> Value {
    serde_json::to_value(payload).expect("a payload serializes")
}

#[tokio::test(start_paused = true)]
async fn a_scan_whose_log_tells_of_no_job_is_asked_a_text_for() {
    let (asked, found) = done_about(Vec::new()).await;
    assert_eq!(asked, [json!(own(1))]);
    assert_eq!(found, [(Outcome::Waits, 1)]);
}

#[tokio::test(start_paused = true)]
async fn a_scan_whose_log_tells_of_old_jobs_is_asked_a_text_for() {
    let (asked, found) = done_about(old_lines()).await;
    assert_eq!(asked, [json!(own(1))]);
    assert_eq!(found, [(Outcome::Waits, 1)]);
}

#[tokio::test(start_paused = true)]
async fn the_rules_own_jobs_are_read_among_old_ones() {
    let mut lines = old_lines();
    let gave_up = JobFailedPayload {
        failure_class: Some(FailureClass::Deterministic),
        ..failed("it reads as nothing", false)
    };
    lines.push(line(8, JobFailed::NAME, of_the_wire(gave_up)));
    let (asked, found) = done_about(lines).await;
    assert_eq!(asked, [] as [Value; 0]);
    assert_eq!(found, [(Outcome::GivesUp, 1)]);
}

#[tokio::test(start_paused = true)]
async fn a_job_that_was_put_back_and_is_in_no_queue_is_lost() {
    let mut lines = old_lines();
    let put_back = JobFailedPayload {
        failure_class: Some(FailureClass::Transient),
        ..failed("the reader was busy", true)
    };
    lines.push(line(8, JobFailed::NAME, of_the_wire(put_back)));
    let (asked, _) = done_about(lines).await;
    assert_eq!(asked, [json!(own(2))]);
}

#[tokio::test(start_paused = true)]
async fn a_result_names_the_content_it_is_about() {
    for (about, asks) in [(CHECKSUM, vec![]), ("another", vec![json!(own(2))])] {
        let done = AnchoredTextJobDone {
            content_checksum: Some(about.to_owned()),
            ..AnchoredTextJobDone::new(AnchoredTextJobDoneAnchoredText::Added)
        };
        let completed = JobCompletedPayload {
            result: Some(done.into()),
            ..JobCompletedPayload::new(own(1), JobType::Yield, FIRST, holder())
        };
        let mut lines = old_lines();
        lines.push(line(8, JobCompleted::NAME, of_the_wire(completed)));
        let (asked, _) = done_about(lines).await;
        assert_eq!(asked, asks, "a result about {about}");
    }
}

/// Nothing is asked for on a guess, and it is counted as what could not be
/// read.
#[tokio::test(start_paused = true)]
async fn a_line_of_the_rules_own_job_that_does_not_read_is_a_read_that_failed() {
    let lines = [
        (JobCompleted::NAME, json!({ "result": { "kind": "text" } })),
        (JobCompleted::NAME, json!({ "result": "added" })),
        (JobFailed::NAME, json!({ "willRetry": "no" })),
        (JobFailed::NAME, json!({ "failureClass": "tired" })),
    ];
    for (kind, mut payload) in lines {
        payload["jobId"] = json!(own(1));
        let (asked, found) = done_about(vec![line(2, kind, payload.clone())]).await;
        assert_eq!(asked, [] as [Value; 0], "{kind} {payload}");
        assert_eq!(found, [(Outcome::Unread, 1)], "{kind} {payload}");
    }
}
