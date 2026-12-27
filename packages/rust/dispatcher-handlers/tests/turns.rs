//! Whose turn it is, held to Protocol's `specs/src/jobs/turn-cases.json`:
//! every case. And what the table does not say: whom a change wakes workers
//! for, and what is kept to go by.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use xynolog::testing::as_id;
use xynolog::types::{Job, JobId, JobQueuedEvent};
use xynolog_dispatcher_handlers::turns::Turns;
use xynolog_protocol_data::{
    JobsTurnCasesJobType as Type, JobsTurnCasesJobYield as Yields, JobsTurnCasesQueueItem as Item,
    JobsTurnCasesStatus as Status, jobs_turn_cases,
};

fn protocol() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../protocol")
}

/// The record of a job of these `params`, as far as a turn goes by it.
fn job(id: &str, job_type: &str, status: &str, created: &str, params: Value) -> Value {
    let mut params = params;
    let more = match job_type {
        "mark" => json!({ "motivation": "highlighting" }),
        _ if params["yields"] == "anchored-text" => json!({ "mediaType": "application/pdf" }),
        _ => json!({ "title": "Ouranos", "storageUri": "file://ouranos.md" }),
    };
    for (name, value) in more.as_object().expect("an object") {
        if params.get(name).is_none() {
            params[name] = value.clone();
        }
    }
    let mut job = json!({
        "status": status,
        "metadata": {
            "id": id, "type": job_type, "userId": "did:web:example.org:users:alice",
            "created": created, "revision": 1, "retryCount": 0, "maxRetries": 1,
        },
        "params": params,
    });
    if status != "pending" {
        job["startedAt"] = json!(created);
    }
    match status {
        "running" => job["progress"] = json!({}),
        "complete" => job["result"] = json!({}),
        "failed" => job["error"] = json!("it broke"),
        _ => {}
    }
    if ["complete", "failed", "cancelled"].contains(&status) {
        job["completedAt"] = json!(created);
    }
    job
}

fn held(job: Value) -> Job {
    serde_json::from_value(job.clone()).unwrap_or_else(|error| panic!("{error}: {job}"))
}

fn stated(item: &Item) -> Job {
    let mut params = json!({ "resourceId": item.resource_id });
    if let Some(yields) = item.yields {
        params["yields"] = json!(match yields {
            Yields::Resource => "resource",
            Yields::AnchoredText => "anchored-text",
        });
    }
    if item.replaces.is_some() {
        params["replaces"] = json!("a checksum");
    }
    let job_type = match item.job_type {
        Type::Mark => "mark",
        Type::Yield => "yield",
    };
    let status = match item.status {
        Status::Pending => "pending",
        Status::Running => "running",
        Status::Complete => "complete",
        Status::Failed => "failed",
        Status::Cancelled => "cancelled",
    };
    let mut job = job(&item.id, job_type, status, &item.created, params);
    if item.rule.is_some() {
        job["metadata"]["rule"] = json!("resource-text");
    }
    if item.stop_asked.is_some() {
        job["cancelRequestedBy"] = json!("did:web:example.org:users:bob");
    }
    held(job)
}

fn id_of(queued: &JobQueuedEvent) -> &JobId {
    match queued {
        JobQueuedEvent::MarkJobQueuedEvent(mark) => &mark.job_id,
        JobQueuedEvent::YieldJobQueuedEvent(yielding) => &yielding.job_id,
    }
}

fn ids<'a>(queued: impl IntoIterator<Item = &'a JobQueuedEvent>) -> Vec<String> {
    queued
        .into_iter()
        .map(|queued| id_of(queued).to_string())
        .collect()
}

#[test]
fn the_pending_jobs_are_given_out_in_the_order_the_table_says_and_no_others() {
    let table = jobs_turn_cases(&protocol()).expect("the table reads as its type");
    assert!(!table.cases.is_empty(), "the table states no case");
    for case in &table.cases {
        // Whichever way round the jobs come to be known.
        for is_reversed in [false, true] {
            let mut jobs: Vec<Job> = case.queue.iter().map(stated).collect();
            if is_reversed {
                jobs.reverse();
            }
            let mut turns = Turns::default();
            for job in &jobs {
                turns.take(job);
            }
            assert_eq!(ids(turns.in_order()), case.turns, "{}", case.why);
            for item in &case.queue {
                let waits =
                    matches!(item.status, Status::Pending) && !case.turns.contains(&item.id);
                assert_eq!(
                    turns.waits(&as_id(&item.id)),
                    waits,
                    "{}: {}",
                    case.why,
                    item.id
                );
            }
        }
    }
}

const FIRST: &str = "2026-10-02T00:00:00.000Z";
const SECOND: &str = "2026-10-02T00:00:01.000Z";
const THIRD: &str = "2026-10-02T00:00:02.000Z";

fn text(id: &str, status: &str, created: &str) -> Value {
    let params = json!({ "resourceId": "res-1", "yields": "anchored-text" });
    job(id, "yield", status, created, params)
}

fn mark(id: &str, resource_id: &str, motivation: &str) -> Value {
    let mut params = json!({ "resourceId": resource_id, "motivation": motivation });
    if motivation == "linking" {
        params["entityTypes"] = json!(["Person"]);
    }
    job(id, "mark", "pending", SECOND, params)
}

fn revised(mut job: Value, revision: u64) -> Job {
    job["metadata"]["revision"] = json!(revision);
    held(job)
}

fn knowing(jobs: impl IntoIterator<Item = Value>) -> Turns {
    let mut turns = Turns::default();
    for job in jobs {
        turns.take(&held(job));
    }
    turns
}

#[test]
fn workers_are_woken_once_for_what_waited_for_a_text_and_for_nothing_else() {
    let (text_id, one, other) = ("job-1", "job-2", "job-3");
    let queue = || {
        [
            text(text_id, "running", FIRST),
            mark(one, "res-1", "highlighting"),
            mark(other, "res-2", "highlighting"),
        ]
    };
    let mut stopped = text(text_id, "running", FIRST);
    stopped["cancelRequestedBy"] = json!("did:web:example.org:users:bob");
    for over in [
        text(text_id, "complete", FIRST),
        text(text_id, "failed", FIRST),
        text(text_id, "cancelled", FIRST),
        stopped,
    ] {
        let mut turns = knowing(queue());
        let over = revised(over, 2);
        assert_eq!(ids(&turns.take(&over)), [one]);
        assert_eq!(ids(&turns.take(&over)), [""; 0], "once");
    }
    // Put back, it is open still.
    let mut turns = knowing(queue());
    assert_eq!(
        ids(&turns.take(&revised(text(text_id, "pending", FIRST), 2))),
        [""; 0]
    );
    assert!(turns.waits(&as_id(one)));
}

#[test]
fn a_job_is_known_as_it_was_last_written_whichever_copy_comes_last() {
    let mut turns = Turns::default();
    turns.take(&revised(mark("job-1", "res-1", "highlighting"), 3));
    let mut running = mark("job-1", "res-1", "highlighting");
    running["status"] = json!("running");
    running["startedAt"] = json!(SECOND);
    running["progress"] = json!({});
    turns.take(&revised(running, 2));
    assert_eq!(ids(turns.in_order()), ["job-1"]);
    turns.forget(&as_id("job-1"));
    assert_eq!(ids(turns.in_order()), [""; 0]);
}

#[test]
fn one_job_of_each_kind_a_claim_can_name_is_the_one_it_would_be_given() {
    let text = |id: &str| {
        let params = json!({ "resourceId": id, "yields": "anchored-text" });
        job(id, "yield", "pending", FIRST, params)
    };
    let resource = |id: &str| {
        let params = json!({ "resourceId": "res-5", "yields": "resource" });
        job(id, "yield", "pending", THIRD, params)
    };
    let turns = knowing([
        mark("job-2", "res-2", "highlighting"),
        mark("job-1", "res-1", "highlighting"),
        mark("job-3", "res-1", "linking"),
        text("job-5"),
        text("job-4"),
        resource("job-7"),
        resource("job-6"),
    ]);
    assert_eq!(
        ids(turns.first_of_each_kind()),
        ["job-4", "job-1", "job-3", "job-6"]
    );
}

#[test]
fn a_text_that_was_made_is_gone_by_while_one_asked_for_before_it_is_not_over() {
    for (earlier, is_gone_by) in [("pending", true), ("running", true), ("failed", false)] {
        let turns = knowing([
            text("job-1", earlier, FIRST),
            text("job-2", "complete", SECOND),
        ]);
        assert_eq!(turns.is_gone_by(&as_id("job-2")), is_gone_by, "{earlier}");
        assert!(!turns.is_gone_by(&as_id("job-1")), "{earlier}");
    }
    // One that was asked for after it says nothing of it.
    let turns = knowing([
        text("job-1", "complete", FIRST),
        text("job-2", "running", SECOND),
    ]);
    assert!(!turns.is_gone_by(&as_id("job-1")));
}

#[test]
fn a_job_whose_parameters_are_not_its_types_is_given_to_nobody() {
    let mut broken = mark("job-1", "res-1", "highlighting");
    broken["params"]["motivation"] = json!("dreaming");
    let turns = knowing([broken, mark("job-2", "res-1", "highlighting")]);
    assert_eq!(ids(turns.in_order()), ["job-2"]);
}
