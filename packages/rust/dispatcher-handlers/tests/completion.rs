//! How a change of a job is written twice, in the log and in the queue
//! (JOBS.md § The record comes first), where a test has it fail between the
//! two, or cross with another: it is done once, and whoever asks again is
//! answered as they would have been.

mod support;

use serde_json::json;
use support::{ALICE, BOB, CAROL, Manner, World, failure, status};
use xynolog::service_tables::dispatcher_messages;
use xynolog::service_texts::dispatcher_messages_refusals_no_answer_in_time;
use xynolog::types::FailureClass;
use xynolog_dispatcher_handlers::record::metadata_mut;

const ENDS: [(&str, &str, &str); 3] = [
    ("completed", "job:completed", "complete"),
    ("failed", "job:failed", "pending"),
    ("released", "job:released", "pending"),
];

/// A job that Bob has.
async fn held(w: &World) -> String {
    let id = w.created("res-1").await;
    let taken = w.takes(BOB, &id, 0).await.expect("answered");
    assert_eq!(taken["accepted"], true);
    id
}

fn status_of(w: &World, id: &str) -> &'static str {
    status(&w.queue.record(id).job)
}

#[tokio::test(start_paused = true)]
async fn an_end_whose_record_was_not_heard_of_is_recorded_once() {
    for (outcome, event, stands) in ENDS {
        let w = World::new();
        let id = held(&w).await;
        w.records.is(Manner::SilentOnceWritten);
        assert_eq!(
            w.ends(BOB, &id, 1, outcome).await,
            failure(
                &dispatcher_messages_refusals_no_answer_in_time("Archivist"),
                Some("peer-unavailable")
            )
        );
        assert_eq!(status_of(&w, &id), "running");

        w.records.is(Manner::Answers);
        tokio::time::sleep(std::time::Duration::from_millis(1)).await;
        for _ in 0..2 {
            let ended = w.ends(BOB, &id, 1, outcome).await.expect("answered");
            assert_eq!(
                (&ended["accepted"], &ended["job"]["status"]),
                (&json!(true), &json!(stands)),
                "{outcome}"
            );
        }
        assert_eq!(w.records.log_of(&id), ["job:assigned", event]);
    }
}

#[tokio::test(start_paused = true)]
async fn an_end_the_queue_could_not_write_is_found_in_the_log_by_whoever_asks_next() {
    for (outcome, event, stands) in ENDS {
        let w = World::new();
        let id = held(&w).await;
        w.queue.is_away_after(0);
        assert_eq!(
            w.ends(BOB, &id, 1, outcome).await,
            failure("the broker is away", Some("peer-unavailable"))
        );
        w.queue.is_away(None);
        assert_eq!(status_of(&w, &id), "running");

        // Whoever asks, and whatever for: here, that it stop.
        let stopped = w
            .sends(ALICE, "job:cancel-requested", json!({ "jobId": id }))
            .await
            .expect("answered");
        let (found, log) = if stands == "complete" {
            ("complete", vec!["job:assigned", event])
        } else {
            ("cancelled", vec!["job:assigned", event, "job:cancelled"])
        };
        assert_eq!(stopped["job"]["status"], found, "{outcome}");
        assert_eq!(w.records.log_of(&id), log);

        let again = w.ends(BOB, &id, 1, outcome).await.expect("answered");
        assert_eq!(again["accepted"], true, "{outcome}: it was his end");
        assert_eq!(w.records.log_of(&id), log);
    }
}

#[tokio::test(start_paused = true)]
async fn an_assignment_the_queue_could_not_write_was_told_to_nobody_and_the_next_is_another() {
    let w = World::new();
    let id = w.created("res-1").await;
    w.queue.is_away_after(0);
    let refused = w.takes(BOB, &id, 0).await;
    assert_eq!(
        refused,
        failure("the broker is away", Some("peer-unavailable"))
    );
    w.queue.is_away(None);
    assert_eq!(status_of(&w, &id), "pending");

    let taken = w.takes(CAROL, &id, 0).await.expect("answered");
    assert_eq!(
        (&taken["accepted"], &taken["job"]["attempt"]),
        (&json!(true), &json!(2))
    );
    assert_eq!(w.records.log_of(&id), ["job:assigned", "job:assigned"]);
}

#[tokio::test(start_paused = true)]
async fn a_change_that_crosses_with_another_is_decided_again_and_recorded_once() {
    let w = World::new();
    let id = held(&w).await;
    w.queue.overtaken(3);
    let ended = w.ends(BOB, &id, 1, "completed").await.expect("answered");
    assert_eq!(ended["accepted"], true);
    assert_eq!(w.records.log_of(&id), ["job:assigned", "job:completed"]);

    let w = World::new();
    let id = held(&w).await;
    w.queue.overtaken(usize::MAX);
    assert_eq!(
        w.ends(BOB, &id, 1, "completed").await,
        failure(
            &format!("Job {id} transition failed after 20 CAS attempts"),
            Some("peer-unavailable")
        )
    );
}

/// Every end there is to say of the first attempt at a job that Bob had, by
/// Bob and by Carol, is accepted where it is `his`, and only there.
async fn is_answered_as_it_ended(w: &World, id: &str, his: &str, case: &str) {
    let (job, log) = (w.queue.record(id), w.records.log_of(id));
    for (outcome, ..) in ENDS {
        for by in [BOB, CAROL] {
            let answer = w.ends(by, id, 1, outcome).await.expect("answered");
            assert_eq!(
                answer["accepted"],
                by == BOB && outcome == his,
                "{case}: {outcome}, by {by}"
            );
        }
    }
    assert_eq!((w.queue.record(id), w.records.log_of(id)), (job, log));
}

#[tokio::test(start_paused = true)]
async fn an_end_said_again_is_accepted_of_who_said_it_and_as_they_did() {
    let stops = |id: &str| json!({ "jobId": id });
    for (outcome, _, stands) in ENDS {
        let w = World::new();
        let id = held(&w).await;
        w.ends(BOB, &id, 1, outcome).await.expect("answered");
        assert_eq!(status_of(&w, &id), stands);
        is_answered_as_it_ended(&w, &id, outcome, stands).await;
        if stands != "pending" {
            continue;
        }

        // It is stopped as it waits: the job says no more of who had it.
        w.sends(ALICE, "job:cancel-requested", stops(&id))
            .await
            .expect("answered");
        assert_eq!(status_of(&w, &id), "cancelled");
        is_answered_as_it_ended(&w, &id, outcome, "stopped as it waited").await;
    }

    // Somebody else has it by now.
    for outcome in ["failed", "released"] {
        let w = World::new();
        let id = held(&w).await;
        w.ends(BOB, &id, 1, outcome).await.expect("answered");
        w.takes(ALICE, &id, 1).await.expect("answered");
        is_answered_as_it_ended(&w, &id, outcome, "had again").await;
    }

    // A stop was asked for, which nothing is tried again after.
    for (outcome, stands) in [("failed", "failed"), ("released", "cancelled")] {
        let w = World::new();
        let id = held(&w).await;
        w.sends(ALICE, "job:cancel-requested", stops(&id))
            .await
            .expect("answered");
        w.ends(BOB, &id, 1, outcome).await.expect("answered");
        assert_eq!(status_of(&w, &id), stands);
        is_answered_as_it_ended(&w, &id, outcome, "stopped as he had it").await;
    }
}

#[tokio::test(start_paused = true)]
async fn a_job_given_back_once_made_was_given_back_though_it_failed() {
    let w = World::new();
    let id = w.created("res-1").await;
    let made = json!({ "resourceId": "res-made", "resourceName": "Ouranos" });
    w.records.has_made(&id, made);
    w.takes(BOB, &id, 0).await.expect("answered");
    w.ends(BOB, &id, 1, "released").await.expect("answered");
    assert_eq!(status_of(&w, &id), "failed");
    is_answered_as_it_ended(&w, &id, "released", "once made").await;
}

/// A holder may say in those same words that it failed.
#[tokio::test(start_paused = true)]
async fn a_job_that_failed_in_the_words_of_one_given_back_once_made_failed_all_the_same() {
    let row = dispatcher_messages()
        .expect("the table reads")
        .errors
        .into_iter()
        .find(|row| row.name == "given-back-once-made")
        .expect("the row");
    let made = json!({ "resourceId": "res-made", "resourceName": "Ouranos" });
    assert_ne!(row.failure_class, FailureClass::Withheld);
    for (is_made, class, case) in [
        (false, row.failure_class, "nothing was made"),
        (true, FailureClass::Withheld, "of another class"),
    ] {
        let w = World::new();
        let id = held(&w).await;
        if is_made {
            w.records.has_made(&id, made.clone());
        }
        // Its budget is spent, so that the failure is its end.
        let mut record = w.queue.record(&id);
        let metadata = metadata_mut(&mut record.job);
        metadata.max_retries = 0;
        metadata.revision += 1;
        w.queue.has(record);
        let failed = json!({
            "jobId": id, "attempt": 1, "outcome": "failed", "error": row.error, "failureClass": class,
        });
        w.sends(BOB, "job:settle", failed).await.expect("answered");
        assert_eq!(status_of(&w, &id), "failed", "{case}");
        is_answered_as_it_ended(&w, &id, "failed", case).await;
    }
}
