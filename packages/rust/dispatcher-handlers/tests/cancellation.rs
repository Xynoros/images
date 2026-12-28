//! A stop somebody asks for (JOBS.md § Cancellation), where it meets another
//! change of the job.

mod support;

use serde_json::{Value, json};
use support::{ALICE, BOB, CAROL, World};

fn stopped(w: &World, by: &str, id: &str) -> impl Future<Output = support::Outcome> + use<> {
    w.sends(by, "job:cancel-requested", json!({ "jobId": id }))
}

fn said(answer: &Value) -> (&Value, &Value, &Value) {
    let job = &answer["job"];
    (
        &answer["accepted"],
        &job["status"],
        &job["cancelRequested"]["by"],
    )
}

#[tokio::test(start_paused = true)]
async fn a_job_that_is_taken_as_somebody_stops_it_is_one_or_the_other_by_which_came_first() {
    let w = World::new();
    let id = w.created("res-1").await;
    let (stop, take) = (stopped(&w, CAROL, &id), w.takes(BOB, &id, 0));
    let (stop, take) = tokio::join!(stop, take);
    let (stop, take) = (stop.expect("answered"), take.expect("answered"));
    assert_eq!(
        said(&stop),
        (&json!(true), &json!("cancelled"), &json!(CAROL))
    );
    assert_eq!(
        said(&take),
        (&json!(false), &json!("cancelled"), &json!(CAROL))
    );
    assert_eq!(w.records.log_of(&id), ["job:cancelled"]);

    let w = World::new();
    let id = w.created("res-1").await;
    let (take, stop) = (w.takes(BOB, &id, 0), stopped(&w, CAROL, &id));
    let (take, stop) = tokio::join!(take, stop);
    assert_eq!(take.expect("answered")["accepted"], true);
    assert_eq!(
        said(&stop.expect("answered")),
        (&json!(true), &json!("running"), &json!(CAROL))
    );
    assert_eq!(
        w.records.log_of(&id),
        ["job:assigned", "job:cancel-accepted"]
    );
}

#[tokio::test(start_paused = true)]
async fn the_first_to_ask_for_a_stop_is_the_one_who_asked() {
    let w = World::new();
    let id = w.created("res-1").await;
    w.takes(BOB, &id, 0).await.expect("answered");
    for by in [CAROL, ALICE] {
        let stop = stopped(&w, by, &id).await.expect("answered");
        assert_eq!(
            said(&stop),
            (&json!(true), &json!("running"), &json!(CAROL))
        );
    }
    let ended = w.ends(BOB, &id, 1, "released").await.expect("answered");
    assert_eq!(
        said(&ended),
        (&json!(true), &json!("cancelled"), &json!(CAROL))
    );
    assert_eq!(
        w.records.log_of(&id),
        ["job:assigned", "job:cancel-accepted", "job:cancelled"]
    );
}
