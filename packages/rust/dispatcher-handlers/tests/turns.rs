//! Whose turn it is, held to Protocol's `specs/src/jobs/turn-cases.json`:
//! every case. And what the table does not say: whom a change makes a turn
//! for, who holds what, and what is kept to go by.

use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use xynolog::testing::as_id;
use xynolog::types::{Job, JobFilter, JobId, UserId};
use xynolog_core::ids::resource_of_job;
use xynolog_dispatcher_handlers::record::Version;
use xynolog_dispatcher_handlers::turns::Turns;
use xynolog_protocol_data::{
    JobsTurnCasesAskedOf as AskedOf, JobsTurnCasesJobType as Type, JobsTurnCasesJobYield as Yields,
    JobsTurnCasesQueueItem as Item, JobsTurnCasesStatus as Status, jobs_turn_cases,
};

const ALICE: &str = "did:web:example.org:users:alice";
/// The account that claims.
const BOB: &str = "did:web:example.org:users:bob";
const CAROL: &str = "did:web:example.org:users:carol";

const FIRST: &str = "2026-10-02T00:00:00.000Z";
const SECOND: &str = "2026-10-02T00:00:01.000Z";

fn protocol() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../protocol")
}

/// A job of these `params`, as far as a turn goes by it: one that runs is held
/// by Bob's worker `one`.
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
            "id": id, "type": job_type, "userId": ALICE,
            "created": created, "revision": 1, "retryCount": 0, "maxRetries": 1,
        },
        "params": params,
    });
    if status != "pending" {
        job["attempt"] = json!(1);
        job["holder"] = json!(BOB);
        job["startedAt"] = json!(created);
        job["progress"] = json!({});
    }
    if ["complete", "failed", "cancelled"].contains(&status) {
        job["completedAt"] = json!(created);
    }
    match status {
        "running" => {
            job["heardAt"] = json!(created);
            job["worker"] = json!("one");
        }
        "failed" => job["error"] = json!("it broke"),
        "cancelled" => job["cancelRequested"] = json!({ "by": ALICE, "at": created }),
        _ => {}
    }
    job
}

fn held(job: Value) -> Job {
    serde_json::from_value(job.clone()).unwrap_or_else(|error| panic!("{error}: {job}"))
}

/// The table's names of what jobs make, as the ids those have.
fn named(case: &[Item], resource_id: &str) -> String {
    case.iter()
        .find(|item| item.makes.as_deref() == Some(resource_id))
        .map_or(resource_id.to_owned(), |item| {
            resource_of_job(&as_id(&item.id)).to_string()
        })
}

fn stated(case: &[Item], item: &Item) -> Job {
    let mut params = json!({ "resourceId": named(case, &item.resource_id) });
    if let Some(yields) = item.yields {
        params["yields"] = json!(match yields {
            Yields::Resource => "resource",
            Yields::AnchoredText => "anchored-text",
        });
    }
    if item.makes.is_some() {
        params["outputMediaType"] = json!("application/pdf");
    }
    if item.replaces.is_some() {
        params["replaces"] = json!("0".repeat(64));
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
    if let Some(asked_of) = item.asked_of {
        job["metadata"]["askedOf"] = json!(match asked_of {
            AskedOf::Claimant => BOB,
            AskedOf::Another => CAROL,
        });
    }
    if item.by_hand.is_some() {
        job.as_object_mut().expect("a job").remove("worker");
    }
    if item.stop_asked.is_some() {
        job["cancelRequested"] = json!({ "by": ALICE, "at": item.created });
    }
    held(job)
}

/// What a worker takes that takes every job.
fn every_job() -> Vec<JobFilter> {
    let marks = [
        "highlighting",
        "commenting",
        "assessing",
        "linking",
        "tagging",
    ]
    .map(|motivation| json!({ "jobType": "mark", "params": { "motivation": motivation } }));
    let yields = [
        json!({ "jobType": "yield", "params": { "yields": "resource" } }),
        json!({ "jobType": "yield",
            "params": { "yields": "anchored-text", "mediaType": "application/pdf" } }),
    ];
    marks
        .into_iter()
        .chain(yields)
        .map(|filter| serde_json::from_value(filter).expect("a filter"))
        .collect()
}

fn turns_of(turns: &Turns) -> Vec<String> {
    turns
        .in_order(&as_id::<UserId>(BOB), &every_job())
        .into_iter()
        .map(|candidate| candidate.id.to_string())
        .collect()
}

#[test]
fn the_pending_jobs_are_given_out_in_the_order_the_table_says_and_no_others() {
    let table = jobs_turn_cases(&protocol()).expect("the table reads as its type");
    assert!(!table.cases.is_empty(), "the table states no case");
    for case in &table.cases {
        // Whichever way round the jobs come to be known.
        for is_reversed in [false, true] {
            let mut jobs: Vec<Job> = case
                .queue
                .iter()
                .map(|item| stated(&case.queue, item))
                .collect();
            if is_reversed {
                jobs.reverse();
            }
            let mut turns = Turns::default();
            for job in &jobs {
                turns.take(job);
            }
            assert_eq!(turns_of(&turns), case.turns, "{}", case.why);
        }
    }
}

fn text(id: &str, status: &str, created: &str) -> Value {
    let params = json!({ "resourceId": "res-1", "yields": "anchored-text" });
    job(id, "yield", status, created, params)
}

fn mark(id: &str, resource_id: &str) -> Value {
    job(
        id,
        "mark",
        "pending",
        SECOND,
        json!({ "resourceId": resource_id }),
    )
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
fn what_waited_for_a_text_and_does_no_more_is_told_of_once_and_nothing_else_is() {
    let queue = || {
        [
            text("job-1", "running", FIRST),
            mark("job-2", "res-1"),
            mark("job-3", "res-2"),
        ]
    };
    let mut stopped = text("job-1", "running", FIRST);
    stopped["cancelRequested"] = json!({ "by": ALICE, "at": SECOND });
    let mut by_hand = text("job-1", "running", FIRST);
    by_hand.as_object_mut().expect("a job").remove("worker");
    for over in [
        text("job-1", "complete", FIRST),
        text("job-1", "failed", FIRST),
        text("job-1", "cancelled", FIRST),
        stopped,
        by_hand,
    ] {
        let mut turns = knowing(queue());
        let over = revised(over, 2);
        assert_eq!(turns.take(&over), [as_id::<JobId>("job-2")]);
        assert!(turns.take(&over).is_empty(), "once");
    }
    // Put back, it is open still.
    let mut turns = knowing(queue());
    let back = turns.take(&revised(text("job-1", "pending", FIRST), 2));
    assert!(back.is_empty(), "{back:?}");
    assert_eq!(turns_of(&turns), ["job-1", "job-3"]);
}

#[test]
fn a_job_is_known_as_it_was_last_written_whichever_copy_comes_last() {
    let mut turns = Turns::default();
    turns.take(&revised(mark("job-1", "res-1"), 3));
    let running = job(
        "job-1",
        "mark",
        "running",
        SECOND,
        json!({ "resourceId": "res-1" }),
    );
    turns.take(&revised(running, 2));
    assert_eq!(turns_of(&turns), ["job-1"]);
    assert_eq!(turns.holding(&as_id("job-1")), None);
    let last = turns.version_of(&as_id("job-1")).expect("it is known");
    turns.forget(&as_id("job-1"), &last);
    assert_eq!(turns_of(&turns), [""; 0]);
}

/// A job made again under its id, once the one before was kept no longer, is
/// written fewer times than that one was.
#[test]
fn a_job_made_again_is_known_in_place_of_the_one_before_whichever_comes_last() {
    let before = || revised(text("job-1", "complete", FIRST), 7);
    let again = || {
        let params = json!({ "resourceId": "res-2" });
        revised(job("job-1", "mark", "pending", SECOND, params), 1)
    };
    let last = Version::of(&before());

    let mut turns = Turns::default();
    turns.take(&before());
    turns.take(&again());
    // A copy of the one before, and word that the queue let go of it, come late.
    turns.take(&before());
    turns.forget(&as_id("job-1"), &last);
    assert_eq!(turns_of(&turns), ["job-1"]);

    // Nothing is left of what the one before was about.
    turns.take(&held(mark("job-2", "res-1")));
    turns.forget(&as_id("job-1"), &Version::of(&again()));
    assert_eq!(turns_of(&turns), ["job-2"]);
}

#[test]
fn a_claim_is_offered_what_its_filters_match_and_nothing_else() {
    let turns = knowing([mark("job-1", "res-1"), text("job-2", "pending", FIRST)]);
    let accepts = [serde_json::from_value(
        json!({ "jobType": "mark", "params": { "motivation": "linking" } }),
    )
    .expect("a filter")];
    assert_eq!(turns.in_order(&as_id::<UserId>(BOB), &accepts), []);
}

#[test]
fn what_an_accounts_workers_hold_is_told_apart_from_what_it_took_by_hand() {
    let running = |id: &str, created: &str| {
        job(
            id,
            "mark",
            "running",
            created,
            json!({ "resourceId": "res-1" }),
        )
    };
    let mut by_hand = running("job-3", FIRST);
    by_hand.as_object_mut().expect("a job").remove("worker");
    let mut another = running("job-4", FIRST);
    another["holder"] = json!(CAROL);
    let turns = knowing([
        running("job-1", SECOND),
        running("job-2", FIRST),
        by_hand,
        another,
        mark("job-5", "res-1"),
    ]);
    let held: Vec<Value> = turns
        .held_by_workers_of(&as_id::<UserId>(BOB))
        .iter()
        .map(|held| json!(held))
        .collect();
    assert_eq!(
        held,
        [
            json!({ "jobId": "job-2", "worker": "one", "attempt": 1 }),
            json!({ "jobId": "job-1", "worker": "one", "attempt": 1 }),
        ]
    );
    let holding = turns.holding(&as_id("job-3")).expect("somebody has it");
    assert_eq!(
        (holding.holder.as_str(), holding.attempt.0, &holding.worker),
        (BOB, 1, &None)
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
    let mut broken = mark("job-1", "res-1");
    broken["params"]["motivation"] = json!("dreaming");
    let turns = knowing([broken, mark("job-2", "res-1")]);
    assert_eq!(turns_of(&turns), ["job-2"]);
}
