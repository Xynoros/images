//! A frame carrying an id its kind refuses (protocol/contract/JOBS.md § Channels):
//! it does not decode, so a request is answered on its failure channel, a
//! one-way command is dropped, and the queue is never asked anything. The
//! gateway refuses such a payload before it is published, so only a frame
//! that did not pass a gateway carries one, and only a test below the bus can
//! send it. Each case has its control: the same frame with ids that pass
//! reaches the queue, which is away and says so.

mod support;

use serde_json::{Value, json};
use support::{ALICE, BOB, World, failure};

const AWAY: &str = "the broker is away";

/// A request, by whom, and how it is refused.
struct Case {
    channel: &'static str,
    by: &'static str,
    request: Value,
    refused: &'static str,
}

fn create(resource_id: &str) -> Value {
    json!({ "key": "a-key", "job": {
        "jobType": "mark", "resourceId": resource_id, "params": { "motivation": "highlighting" },
    } })
}

#[tokio::test(start_paused = true)]
async fn a_request_that_carries_an_id_that_is_not_one_is_refused_before_the_queue_is_asked() {
    let w = World::new();
    w.queue.is_away(Some(AWAY));
    let end = |job_id: &str| json!({ "jobId": job_id, "attempt": 1, "outcome": "completed" });
    let of = |job_id: &str| json!({ "jobId": job_id });
    for (case, passes) in [
        (
            Case {
                channel: "job:create",
                by: ALICE,
                request: create(".."),
                refused: "a job:create that is not a JobCreateCommand: ",
            },
            create("res-1"),
        ),
        (
            Case {
                channel: "job:create",
                by: "alice",
                request: create("res-1"),
                refused: "a job:create that is not a JobCreateCommand: ",
            },
            create("res-1"),
        ),
        (
            Case {
                channel: "job:take",
                by: ALICE,
                request: json!({ "jobId": "a b", "lastAttempt": 0 }),
                refused: "a job:take that is not a JobTakeCommand: ",
            },
            json!({ "jobId": "job-1", "lastAttempt": 0 }),
        ),
        (
            Case {
                channel: "job:claim",
                by: "",
                request: json!({ "worker": "one" }),
                refused: "a job:claim that is not a JobClaimCommand: ",
            },
            json!({ "worker": "one" }),
        ),
        (
            Case {
                channel: "job:settle",
                by: ALICE,
                request: end("a b"),
                refused: "a job:settle that is not a JobSettleCommand: ",
            },
            end("job-1"),
        ),
        // A cancellation names its job, whatever else it states.
        (
            Case {
                channel: "job:cancel-requested",
                by: ALICE,
                request: json!({}),
                refused: "a job:cancel-requested that is not a JobCancelRequest: ",
            },
            of("job-1"),
        ),
        (
            Case {
                channel: "job:cancel-requested",
                by: ALICE,
                request: of(""),
                refused: "a job:cancel-requested that is not a JobCancelRequest: ",
            },
            of("job-1"),
        ),
        (
            Case {
                channel: "job:status-requested",
                by: ALICE,
                request: of("a/b"),
                refused: "a job:status-requested that is not a JobStatusRequest: ",
            },
            of("job-1"),
        ),
    ] {
        let Case {
            channel,
            by,
            request,
            refused,
        } = case;
        let refusal = w.sends(by, channel, request.clone()).await;
        let refusal = refusal.expect_err("it is refused");
        let message = refusal["message"].as_str().expect("its message");
        assert!(message.starts_with(refused), "{request}: {message}");
        assert_eq!(refusal.get("code"), None, "{request}");

        assert_eq!(
            w.sends(ALICE, channel, passes).await,
            failure(AWAY, Some("peer-unavailable")),
            "{channel}: the queue is asked"
        );
    }
}

#[tokio::test(start_paused = true)]
async fn a_one_way_command_for_a_job_id_that_is_not_one_is_dropped() {
    let w = World::new();
    let id = w.created("res-1").await;
    w.takes(BOB, &id, 0).await.expect("it is his");
    for (channel, rest) in [
        (
            "job:report-progress",
            json!({ "attempt": 1, "progress": { "percentage": 50 } }),
        ),
        (
            "job:checkpoint",
            json!({ "attempt": 1, "completedUnits": ["highlighting"] }),
        ),
    ] {
        let of = |job_id: &str| {
            let mut payload = rest.clone();
            payload["jobId"] = json!(job_id);
            payload
        };
        let held = w.queue.record(&id);
        w.tells(BOB, channel, of("a b")).await;
        assert_eq!(w.queue.record(&id), held, "{channel} for `a b`");
        w.tells(BOB, channel, of(&id)).await;
        assert_ne!(w.queue.record(&id), held, "{channel} for the job");
    }
}
