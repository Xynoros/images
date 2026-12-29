//! The line that what changes a job stands in (JOBS.md § Channels, § The
//! record comes first), where a test holds the clock, the queue and the
//! Archivist: how long an Archivist that says nothing keeps whom waiting, and
//! what is written when.

mod support;

use serde_json::{Value, json};
use std::time::Duration;
use support::{
    ALICE, BOB, CAROL, Manner, PROGRESS_EVERY, Said, WAITED_FOR, Word, World, failure, status,
};
use tokio::time::{Instant, sleep};
use xynolog::service_texts::dispatcher_messages_refusals_no_answer_in_time;
use xynolog::testing::as_id;

fn no_answer() -> support::Outcome {
    failure(
        &dispatcher_messages_refusals_no_answer_in_time("Archivist"),
        Some("peer-unavailable"),
    )
}

#[tokio::test(start_paused = true)]
async fn whoever_waits_behind_an_archivist_that_says_nothing_waits_with_the_first_and_no_longer() {
    let w = World::new();
    let (first, second) = (w.created("res-1").await, w.created("res-2").await);
    w.records.is(Manner::Silent);
    let began = Instant::now();

    let one = w.takes(BOB, &first, 0);
    sleep(Duration::from_secs(1)).await;
    let behind = w.takes(CAROL, &second, 0);
    // What only reads stands in no line.
    let status = w.sends(ALICE, "job:status-requested", json!({ "jobId": first }));
    assert_eq!(status.await.expect("its status")["status"], "pending");
    assert_eq!(began.elapsed(), Duration::from_secs(1));

    assert_eq!(one.await, no_answer());
    assert_eq!(began.elapsed(), WAITED_FOR);
    assert_eq!(behind.await, no_answer());
    assert_eq!(
        began.elapsed(),
        WAITED_FOR,
        "it waits for no answer of its own"
    );

    // Nothing became of either, and whoever comes later is tried again.
    for id in [&first, &second] {
        assert_eq!(status_of(&w, id), "pending");
        assert_eq!(w.records.log_of(id), [""; 0]);
    }
    w.records.is(Manner::Answers);
    sleep(Duration::from_millis(1)).await;
    let taken = w.takes(BOB, &first, 0).await.expect("it is there again");
    assert_eq!(taken["accepted"], true);
}

fn status_of(w: &World, id: &str) -> &'static str {
    status(&w.queue.record(id).job)
}

#[tokio::test(start_paused = true)]
async fn requests_are_answered_in_the_order_they_came() {
    let w = World::new();
    let id = w.created("res-1").await;
    let (bob, carol) = (w.takes(BOB, &id, 0), w.takes(CAROL, &id, 0));
    // Whoever is waited for first.
    let carol = carol.await.expect("answered");
    let bob = bob.await.expect("answered");
    assert_eq!(
        (&bob["accepted"], &carol["accepted"]),
        (&json!(true), &json!(false))
    );
    assert_eq!(carol["job"]["holder"], BOB);
}

#[tokio::test(start_paused = true)]
async fn a_job_whose_assignment_was_not_recorded_lets_those_that_waited_already_go_first() {
    let w = World::new();
    w.registered(BOB).await;
    let first = w.created_at("res-1", "2026-10-01T00:00:00.000Z").await;
    let second = w.created_at("res-2", "2026-10-01T00:00:00.001Z").await;
    let later = w.created_at("res-3", "9999-10-01T00:00:00.000Z").await;
    w.records.is(Manner::Refuses("the disk is full"));
    assert_eq!(
        w.claims(BOB).await,
        failure("the disk is full", Some("peer-unavailable"))
    );
    assert_eq!(status_of(&w, &first), "pending");

    w.records.is(Manner::Answers);
    let claimed = w.claims(BOB).await.expect("the other waits");
    assert_eq!(claimed["job"]["metadata"]["id"], second);
    w.ends(BOB, &second, 1, "completed")
        .await
        .expect("answered");
    let claimed = w.claims(BOB).await.expect("the first waits still");
    assert_eq!(claimed["job"]["metadata"]["id"], first);
    assert_eq!(status_of(&w, &later), "pending", "it was asked for since");
}

#[tokio::test(start_paused = true)]
async fn a_worker_is_given_the_job_that_was_written_as_its_own_though_that_was_heard_of_late() {
    for word in [Word::NotThere, Word::Lost] {
        let w = World::new();
        w.registered(BOB).await;
        let first = w.created_at("res-1", "2026-10-01T00:00:00.000Z").await;
        let second = w.created_at("res-2", "2026-10-01T00:00:00.001Z").await;
        w.queue.says_of_the_next(word);
        let mut claimed = w.claims(BOB).await;
        if word == Word::Lost {
            assert_eq!(
                claimed,
                failure("the broker is away", Some("peer-unavailable"))
            );
            claimed = w.claims(BOB).await;
        }
        let claimed = claimed.expect("a job waits");
        assert_eq!(claimed["job"]["metadata"]["id"], first, "{word:?}");
        assert_eq!(w.records.log_of(&first), ["job:assigned"], "{word:?}");
        assert_eq!(status_of(&w, &second), "pending", "{word:?}");
    }
}

#[tokio::test(start_paused = true)]
async fn a_job_whose_resource_the_record_does_not_hold_ends_in_the_records_words() {
    let w = World::new();
    let id = w.created("res-1").await;
    w.records.is(Manner::HoldsNone);
    let taken = w.takes(BOB, &id, 0).await.expect("answered");
    assert_eq!(taken["accepted"], false);
    assert_eq!(
        (&taken["job"]["status"], &taken["job"]["error"]),
        (&json!("failed"), &json!("Resource not found"))
    );
    assert_eq!(status_of(&w, &id), "failed");
}

fn halfway(id: &str, percentage: u64) -> Value {
    json!({ "jobId": id, "attempt": 1, "progress": { "percentage": percentage } })
}

/// How far the job's record says it is.
fn reached(w: &World, id: &str) -> Value {
    json!(w.queue.record(id).job)["progress"]["percentage"].clone()
}

#[tokio::test(start_paused = true)]
async fn progress_is_recorded_no_more_often_than_that_and_the_latest_of_what_waited() {
    let w = World::new();
    let id = w.created("res-1").await;
    w.takes(BOB, &id, 0).await.expect("it is his");
    w.queue.said();

    w.tells(BOB, "job:report-progress", halfway(&id, 10)).await;
    assert_eq!(reached(&w, &id), 10, "the first at once");
    for percentage in [20, 30] {
        w.tells(BOB, "job:report-progress", halfway(&id, percentage))
            .await;
    }
    assert_eq!(reached(&w, &id), 10);
    sleep(PROGRESS_EVERY - Duration::from_millis(1)).await;
    assert_eq!(reached(&w, &id), 10);
    sleep(Duration::from_millis(2)).await;
    assert_eq!(reached(&w, &id), 30);
    assert_eq!(
        w.queue.said(),
        [3, 4].map(|revision| Said::Stands(as_id(&id), "running", revision))
    );

    // What waited when the attempt ended is how far it got.
    w.tells(BOB, "job:report-progress", halfway(&id, 90)).await;
    w.ends(BOB, &id, 1, "completed").await.expect("answered");
    assert_eq!(reached(&w, &id), 90);
    sleep(PROGRESS_EVERY * 2).await;
    assert_eq!(json!(w.queue.record(&id).job)["metadata"]["revision"], 5);
}

#[tokio::test(start_paused = true)]
async fn a_report_or_a_checkpoint_of_an_attempt_that_is_not_the_senders_changes_nothing() {
    let w = World::new();
    let id = w.created("res-1").await;
    w.takes(BOB, &id, 0).await.expect("it is his");
    let held = w.queue.record(&id);
    let units = |attempt: u64| json!({ "jobId": id, "attempt": attempt, "completedUnits": ["highlighting"] });
    let next = |mut report: Value| {
        report["attempt"] = json!(2);
        report
    };
    w.tells(CAROL, "job:report-progress", halfway(&id, 10))
        .await;
    w.tells(BOB, "job:report-progress", next(halfway(&id, 10)))
        .await;
    w.tells(CAROL, "job:checkpoint", units(1)).await;
    w.tells(BOB, "job:checkpoint", units(2)).await;
    assert_eq!(w.queue.record(&id), held);

    w.queue.said();
    w.tells(BOB, "job:checkpoint", units(1)).await;
    assert_eq!(
        json!(w.queue.record(&id).job)["metadata"]["completedUnits"],
        json!(["highlighting"])
    );
    assert_eq!(w.queue.said(), [], "nobody is told of a checkpoint");
}

/// Its queue wrote that he has the job, and was away before it could say so.
#[tokio::test(start_paused = true)]
async fn whoever_registers_is_told_of_a_job_whose_assignment_was_heard_of_late() {
    let w = World::new();
    w.registered(BOB).await;
    let id = w.created("res-1").await;
    w.queue.says_of_the_next(Word::Lost);
    w.claims(BOB).await.expect_err("the broker is away");

    let again = json!({ "client": "a-client", "number": 2, "workers": [] });
    w.queue.is_away(Some("the broker is away"));
    assert_eq!(
        w.sends(BOB, "job:register-workers", again.clone()).await,
        failure("the broker is away", Some("peer-unavailable"))
    );
    w.queue.is_away(None);
    let registered = w.sends(BOB, "job:register-workers", again).await;
    assert_eq!(
        registered.expect("it is registered"),
        json!({ "held": [{ "jobId": id, "worker": "one", "attempt": 1 }] })
    );
}

/// The queue wrote that his attempt is over, and was away before it could say
/// so.
#[tokio::test(start_paused = true)]
async fn a_report_that_comes_too_late_to_be_recorded_delays_none_of_the_next_attempts() {
    let w = World::new();
    let id = w.created("res-1").await;
    w.takes(BOB, &id, 0).await.expect("it is his");
    w.queue.says_of_the_next(Word::Lost);
    w.ends(BOB, &id, 1, "failed")
        .await
        .expect_err("the broker is away");
    w.tells(BOB, "job:report-progress", halfway(&id, 90)).await;

    w.takes(CAROL, &id, 1).await.expect("it is hers");
    let hers = json!({ "jobId": id, "attempt": 2, "progress": { "percentage": 10 } });
    w.tells(CAROL, "job:report-progress", hers).await;
    assert_eq!(reached(&w, &id), 10);
}
