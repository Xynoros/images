//! What the log says a job yields and what asked for it, and which completion of
//! one is recorded; and the engines a knowledge base names for its jobs.

use super::unread::asked;
use super::{Kb, PERSON, PICTURE, by_hand, object};
use crate::bus;
use serde_json::{Value, json};
use xynolog::channels::{
    BrowseEnginesRequested, Channel, JobAssign, JobComplete, JobConclude, JobStart,
};
use xynolog_logging::testing::{logged_by, logging};

const WORKER: &str = "did:web:kb.example:agents:xynolog-worker";
const DISPATCHER: &str = "did:web:kb.example:agents:xynolog-dispatcher";
const JOB: &str = "job-1";

/// Send `more` of a `yield` job on `resource` on `channel`, and answer the
/// event it left, if it left one: its type and its payload.
async fn sent(
    kb: &Kb,
    resource: &str,
    (sender, channel): (&str, &str),
    more: Value,
) -> Option<(Value, Value)> {
    let mut command = json!({
        "_userId": sender,
        "resourceId": resource,
        "jobId": JOB,
        "jobType": "yield",
    });
    for (name, value) in more.as_object().expect("an object") {
        command[name] = value.clone();
    }
    let before = kb.events_of(resource).len();
    let answered = bus::handle(&kb.archivist, channel, &object(command)).await;
    assert!(answered.is_none(), "{channel} is not answered");
    let mut events = kb.events_of(resource);
    assert!(events.len() <= before + 1, "{channel} leaves one at most");
    let event = (events.len() > before).then(|| events.pop());
    event.flatten().map(|event| {
        let mut payload = event["payload"].clone();
        let members = payload.as_object_mut().expect("a payload is an object");
        assert_eq!(members.remove("jobId"), Some(json!(JOB)));
        assert_eq!(members.remove("jobType"), Some(json!("yield")));
        (event["type"].clone(), payload)
    })
}

fn recorded(kind: &str, payload: Value) -> Option<(Value, Value)> {
    Some((json!(kind), payload))
}

#[test]
fn what_a_job_yields_and_the_rule_that_asked_for_it_are_recorded() {
    by_hand(async {
        let kb = Kb::new();
        let resource = kb.resource("file://a.png", PICTURE).await;
        let assigned = json!({
            "holder": WORKER,
            "requester": DISPATCHER,
            "yields": "anchored-text",
            "rule": "resource-text",
        });
        let mut said = assigned.clone();
        said["resourceId"] = json!(resource);
        assert_eq!(
            sent(&kb, &resource, (DISPATCHER, JobAssign::NAME), assigned).await,
            recorded("job:assigned", said)
        );
        let yields = json!({ "yields": "anchored-text" });
        assert_eq!(
            sent(&kb, &resource, (WORKER, JobStart::NAME), yields.clone()).await,
            recorded("job:started", yields)
        );
        let cancelled = json!({
            "outcome": "cancelled",
            "requester": DISPATCHER,
            "rule": "resource-text",
        });
        let said = json!({ "requester": DISPATCHER, "rule": "resource-text" });
        assert_eq!(
            sent(&kb, &resource, (DISPATCHER, JobConclude::NAME), cancelled).await,
            recorded("job:cancelled", said)
        );
    });
}

const COMPLETED: &str = "surface::tests::jobs::a_completion_of_another_thing_than_the_job_yields";

/// What each job makes, a decline, and a completion that does not say, by whether
/// it is recorded of a job that yields a text and of one that yields a resource.
fn completions() -> [(Option<Value>, [bool; 2]); 4] {
    let text = json!({ "anchoredText": "added", "contentChecksum": "0".repeat(64) });
    [
        (Some(text), [true, false]),
        (
            Some(json!({
                "resourceId": "res-made",
                "resourceName": "A summary",
                "truncated": false,
                "citations": 0,
                "citationsDropped": 0,
            })),
            [false, true],
        ),
        (
            Some(json!({ "declined": true, "reason": "encrypted" })),
            [true, true],
        ),
        (None, [true, true]),
    ]
}

/// The stream's first word of the job says which it is, whether it is the
/// assignment's or the start's.
#[test]
fn a_completion_of_another_thing_than_the_job_yields() {
    logging();
    by_hand(async {
        for (result, is_recorded) in completions() {
            for (yields, is_recorded) in ["anchored-text", "resource"].into_iter().zip(is_recorded)
            {
                let kb = Kb::new();
                let resource = kb.resource("file://a.png", PICTURE).await;
                let assigned = json!({ "holder": WORKER, "requester": PERSON, "yields": yields });
                sent(&kb, &resource, (DISPATCHER, JobAssign::NAME), assigned).await;
                let mut completed = json!({});
                if let Some(result) = &result {
                    completed["result"] = result.clone();
                }
                let left = sent(&kb, &resource, (WORKER, JobComplete::NAME), completed).await;
                assert_eq!(left.is_some(), is_recorded, "{yields}: {result:?}");
            }
        }
    });
}

#[test]
fn a_completion_that_is_not_recorded_is_logged() {
    let lines: Vec<Value> = logged_by(COMPLETED)
        .into_iter()
        .filter(|line| line["level"] == "warn")
        .map(Value::Object)
        .collect();
    let said = |yields: &str, made: &str| {
        json!({
            "level": "warn",
            "message": "job:complete of another thing than the job yields",
            "component": "stower",
            "jobId": JOB,
            "yields": yields,
            "made": made,
        })
    };
    assert_eq!(
        lines,
        [
            said("resource", "anchored-text"),
            said("anchored-text", "resource")
        ]
    );
}

#[test]
fn each_engine_is_named_with_what_it_yields() {
    by_hand(async {
        let mut kb = Kb::new();
        let engine = |model: &str| json!({ "provider": "anthropic", "model": model });
        let engines = json!({
            "jobs": {
                "mark": { "tagging": engine("a-model") },
                "yield": { "resource": engine("a-model") },
            },
            "actors": { "gatherer": engine("another-model") },
        });
        kb.archivist.config.engines = serde_json::from_value(engines).expect("they are read");
        let answered = asked(&kb, BrowseEnginesRequested::NAME, json!({})).await;
        assert_eq!(
            answered.expect("it is answered")["response"]["engines"],
            json!([
                {
                    "engine": engine("a-model"),
                    "jobs": [
                        { "jobType": "mark", "params": { "motivation": "tagging" } },
                        { "jobType": "yield", "params": { "yields": "resource" } },
                    ],
                },
                { "engine": engine("another-model") },
            ])
        );
    });
}
