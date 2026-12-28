//! Whether a job is tried again, held to Protocol's
//! `specs/src/jobs/retry-cases.json`: every case. And what each change keeps
//! of the job and what it drops (JOBS.md § The state machine).

use std::path::Path;

use serde_json::{Value, json};
use xynolog::testing::as_id;
use xynolog::types::{FailureClass, Job, JobError, JobMetadata, JobPending, JobRunning, UserId};
use xynolog_dispatcher_handlers::checkpoint::Checkpoint;
use xynolog_dispatcher_handlers::transitions::{
    assigned, cancelled, checkpointed, completed, failed, given_back, is_tried_again, let_go,
    stop_asked, tried_again, without_a_resource,
};
use xynolog_protocol_data::{JobsRetryCasesFailureClass, jobs_retry_cases};

const ALICE: &str = "did:web:example.org:users:alice";
const BOB: &str = "did:web:example.org:users:bob";
const LONG_AGO: &str = "2026-10-07T00:00:01.000Z";

fn metadata(retry_count: i64, max_retries: i64) -> Value {
    json!({
        "id": "job-1", "type": "mark", "userId": ALICE, "created": LONG_AGO, "revision": 4,
        "retryCount": retry_count, "maxRetries": max_retries,
    })
}

#[test]
fn a_job_is_tried_again_exactly_when_the_table_says() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../protocol");
    let table = jobs_retry_cases(&root).expect("the table reads as its type");
    assert!(!table.cases.is_empty(), "the table states no case");
    for case in &table.cases {
        let metadata: JobMetadata =
            serde_json::from_value(metadata(case.retry_count, case.max_retries)).expect("metadata");
        let class = case.failure_class.as_ref().map(|class| match class {
            JobsRetryCasesFailureClass::Transient => FailureClass::Transient,
            JobsRetryCasesFailureClass::Deterministic => FailureClass::Deterministic,
            JobsRetryCasesFailureClass::Withheld => FailureClass::Withheld,
        });
        let (stop_asked, made) = (case.stop_asked.is_some(), case.resource_made.is_some());
        assert_eq!(
            is_tried_again(&metadata, class, stop_asked, made),
            case.retries,
            "{}",
            case.why
        );
    }
}

fn running() -> JobRunning {
    serde_json::from_value(json!({
        "status": "running",
        "metadata": metadata(0, 1),
        "params": { "resourceId": "res-1", "motivation": "highlighting" },
        "attempt": 3, "holder": BOB, "worker": "one", "startedAt": LONG_AGO, "heardAt": LONG_AGO,
        "progress": { "percentage": 50 },
        "lastAttempt": { "attempt": 2, "holder": ALICE, "endedAt": LONG_AGO },
    }))
    .expect("a job")
}

/// The job without the moment it was written at, which is now.
fn dated(job: impl Into<Job>, at: &[&str]) -> Value {
    let mut job = json!(job.into());
    let named = at.join("/");
    let moment = job
        .pointer(&format!("/{named}"))
        .and_then(Value::as_str)
        .unwrap_or_else(|| panic!("{job} has no {named}"))
        .to_owned();
    assert!(moment.as_str() > LONG_AGO, "{named} is now: {moment}");
    let (last, before) = at.split_last().expect("a member");
    let holding = before.iter().fold(&mut job, |job, name| &mut job[*name]);
    holding.as_object_mut().expect("an object").remove(*last);
    job
}

/// `metadata` and `params` as they were, and `more`.
fn with(more: Value) -> Value {
    let mut job = json!({
        "metadata": metadata(0, 1),
        "params": { "resourceId": "res-1", "motivation": "highlighting" },
    });
    for (name, value) in more.as_object().expect("an object") {
        job[name] = value.clone();
    }
    job
}

#[test]
fn an_attempt_begins_with_nothing_of_the_one_before_but_that_it_was() {
    let last = json!({ "attempt": 2, "holder": ALICE, "endedAt": LONG_AGO });
    let waits: JobPending =
        serde_json::from_value(with(json!({ "status": "pending", "lastAttempt": last })))
            .expect("a job");
    let bob: UserId = as_id(BOB);
    let taken = assigned(&waits, xynolog::types::JobAttempt(3), bob, None);
    assert_eq!(taken.started_at, taken.heard_at);
    let mut taken = dated(taken, &["startedAt"]);
    taken.as_object_mut().expect("a job").remove("heardAt");
    assert_eq!(
        taken,
        with(json!({
            "status": "running", "attempt": 3, "holder": BOB, "progress": {}, "lastAttempt": last,
        }))
    );
}

#[test]
fn a_job_that_waits_again_keeps_of_the_attempt_only_how_it_ended() {
    let back = dated(given_back(&running()), &["lastAttempt", "endedAt"]);
    let last = json!({ "attempt": 3, "holder": BOB });
    assert_eq!(
        back,
        with(json!({ "status": "pending", "lastAttempt": last }))
    );

    let error = JobError("the model timed out".to_owned());
    let again = tried_again(&running(), error, Some(FailureClass::Transient));
    let again = dated(again, &["lastAttempt", "endedAt"]);
    let last = json!({
        "attempt": 3, "holder": BOB, "error": "the model timed out", "failureClass": "transient",
    });
    assert_eq!(
        again,
        with(json!({ "status": "pending", "metadata": metadata(1, 1), "lastAttempt": last }))
    );
}

#[test]
fn a_job_that_ended_says_who_had_it_and_how_far_they_were() {
    let theirs = json!({
        "attempt": 3, "holder": BOB, "startedAt": LONG_AGO, "progress": { "percentage": 50 },
    });
    let ended = |more: Value| {
        let mut job = with(theirs.clone());
        for (name, value) in more.as_object().expect("an object") {
            job[name] = value.clone();
        }
        job
    };
    assert_eq!(
        dated(completed(&running(), None), &["completedAt"]),
        ended(json!({ "status": "complete" }))
    );
    assert_eq!(
        dated(
            failed(&running(), JobError("it broke".to_owned()), None),
            &["completedAt"]
        ),
        ended(json!({ "status": "failed", "error": "it broke" }))
    );
    let stopping = stop_asked(&running(), as_id(ALICE));
    let stop = stopping.cancel_requested.clone().expect("a stop");
    assert_eq!(
        dated(let_go(&stopping, stop.clone()), &["completedAt"]),
        ended(json!({ "status": "cancelled", "cancelRequested": stop }))
    );
}

#[test]
fn a_job_nobody_had_ends_with_nobody_named() {
    let waits: JobPending =
        serde_json::from_value(with(json!({ "status": "pending" }))).expect("a job");
    let stopped = cancelled(&waits, as_id(ALICE));
    let at = stopped.completed_at.clone();
    assert_eq!(
        dated(stopped, &["completedAt"]),
        with(json!({ "status": "cancelled", "cancelRequested": { "by": ALICE, "at": at } }))
    );
    let words = JobError("Resource not found".to_owned());
    assert_eq!(
        dated(without_a_resource(&waits.into(), words), &["completedAt"]),
        with(json!({ "status": "failed", "error": "Resource not found" }))
    );
}

#[test]
fn a_checkpoint_says_that_its_holder_was_heard_of() {
    let checkpoint = Checkpoint {
        completed_units: vec!["highlighting".to_owned()],
        unit_cursors: None,
    };
    let job = dated(checkpointed(&running(), &checkpoint), &["heardAt"]);
    let mut expected = json!(running());
    expected.as_object_mut().expect("a job").remove("heardAt");
    expected["metadata"]["completedUnits"] = json!(["highlighting"]);
    assert_eq!(job, expected);
}
