//! One engine at work at a knowledge base: what it claims, and what ends its
//! work.

use serde_json::{Map, Value, json};
use std::sync::Arc;
use std::time::Duration;
use tokio_util::sync::CancellationToken;
use xynolog::service_texts::worker_messages_errors_job_stalled;
use xynolog::testing::ContentCall;
use xynolog::types::ConnectionState;
use xynolog_inference::error::{InferenceError, LimitsUnstatedError};
use xynolog_logging::testing::logging;
use xynolog_pdf_text::scripted::ScriptedTexts;
use xynolog_worker_jobs::testing::{Rig, says_nothing_of_its_making, window};

use crate::engine::{EngineAtWork, There};
use crate::testing::{both_programs, generations, texts};
use crate::tests::{
    BEFORE_LONG, Model, a_little_passes, at, before_long, ended, ends, engine, generating,
    giving_text, knowledge_base, listed, lists, marking, marks, reader, said, sequence,
    with_readers,
};

/// How long a held job may show no activity, and how long after that it can be
/// before it is found.
const STALLS_AFTER: Duration = Duration::from_secs(900);
const FOUND_WITHIN: Duration = Duration::from_secs(61);

/// Holds that `there` is in trouble because its stream ended.
fn lost_its_stream(there: &There) {
    let why = there.trouble().expect("there is trouble");
    assert_eq!(why, "the stream there ended: nothing more can be claimed");
}

/// Have `engine` at work `there` until `meanwhile` has happened, and the
/// service is told to stop.
async fn worked(engine: &EngineAtWork<Model>, there: &There, meanwhile: impl Future<Output = ()>) {
    let stopping = CancellationToken::new();
    let stop = async {
        meanwhile.await;
        stopping.cancel();
    };
    before_long(async { tokio::join!(engine.work(there, &stopping), stop) }).await;
    assert_eq!(there.trouble(), None);
}

fn claims(rig: &Rig) -> usize {
    rig.sent("job:claim").len()
}

#[tokio::test(start_paused = true)]
async fn each_job_claimed_is_done_and_the_next_is_claimed_when_its_attempt_is_over() {
    let rig = knowledge_base();
    rig.queue(marking("job-1", "highlighting"));
    rig.queue(marking("job-2", "highlighting"));
    let engine = engine(&rig, &Model::finding(&[]), marks("highlighting"));
    let meanwhile = async {
        a_little_passes().await;
        assert_eq!(ended(&rig, "completed"), ["job-1", "job-2"]);
        // One claim when it began, and one as each attempt ended: the last was told nothing is pending.
        assert_eq!(claims(&rig), 3);
    };
    worked(&engine, &at(&rig), meanwhile).await;
}

#[tokio::test(start_paused = true)]
async fn a_refused_claim_refuses_nothing_and_the_engine_claims_again_when_it_is_woken() {
    logging();
    let rig = knowledge_base();
    rig.refuse_claims(Some(
        json!({ "code": "peer-unavailable", "message": "The queue cannot be reached" }),
    ));
    let engine = engine(&rig, &Model::finding(&[]), marks("highlighting"));
    let meanwhile = async {
        a_little_passes().await;
        assert_eq!(claims(&rig), 1);
        rig.refuse_claims(None);
        let job = marking("job-1", "highlighting");
        rig.queue(job.clone());
        rig.announce(&job);
        a_little_passes().await;
        assert_eq!(ended(&rig, "completed"), ["job-1"]);
    };
    worked(&engine, &at(&rig), meanwhile).await;
}

#[test]
fn a_refusal_of_a_claim_is_said_in_the_log() {
    assert_eq!(
        said(
            "engine::a_refused_claim_refuses_nothing_and_the_engine_claims_again_when_it_is_woken",
            "claim-declined"
        ),
        [json!({
            "level": "warn",
            "domain": "test.local",
            "code": "bus.peer-unavailable",
            "refusal": "The queue cannot be reached",
        })]
    );
}

/// `generating`, with `change` made to what it states.
fn generating_with(id: &str, change: impl FnOnce(&mut Map<String, Value>)) -> Value {
    let mut job = generating(id);
    change(job["params"].as_object_mut().expect("params"));
    job
}

#[tokio::test(start_paused = true)]
async fn a_job_whose_params_are_not_its_type_s_fails_as_it_is_claimed_and_the_next_is_claimed() {
    let rig = knowledge_base();
    rig.queue(generating_with("no-whole-number", |params| {
        params.insert("maxTokens".to_owned(), json!(300.5));
    }));
    rig.queue(generating_with("no-title", |params| {
        params.remove("title");
    }));
    rig.queue(generating_with("no-location", |params| {
        params.insert("storageUri".to_owned(), json!(""));
    }));
    rig.queue(generating("a-generation"));
    let model = Model::finding(&[]);
    let engine = engine(&rig, &model, generations());
    let meanwhile = async {
        a_little_passes().await;
        let failures: Vec<Value> = ends(&rig, "failed")
            .iter()
            .map(|failed| {
                // The SDK's claims fail each before the engine is handed it, and say nothing of an instrument.
                assert_eq!(failed.get("instrument"), None);
                json!([failed["jobId"], failed["error"], failed["failureClass"]])
            })
            .collect();
        let faulty = |fault: &str| {
            format!("the params of a `yield` job are not `YieldJobParams`'s: {fault}")
        };
        assert_eq!(
            failures,
            [
                json!([
                    "no-whole-number",
                    faulty("its `maxTokens` is malformed"),
                    "deterministic"
                ]),
                json!(["no-title", faulty("it has no `title`"), "deterministic"]),
                json!([
                    "no-location",
                    faulty("its `storageUri` is malformed"),
                    "deterministic"
                ]),
            ]
        );
        // None was begun: the model was asked for the fourth alone.
        assert_eq!(ended(&rig, "completed"), ["a-generation"]);
        model.asked(1).await;
    };
    worked(&engine, &at(&rig), meanwhile).await;
}

/// The gateway never takes what it asks first, and nothing more is done for it.
#[tokio::test(start_paused = true)]
async fn a_held_job_that_stalls_is_failed_and_is_trouble_that_says_which_and_how_long_it_was_silent()
 {
    let rig = knowledge_base();
    rig.queue(generating("job-1"));
    let _never_taken = rig.hold_uploads();
    let engine = engine(&rig, &Model::finding(&[]), generations());
    let there = at(&rig);
    let never = CancellationToken::new();
    let mut working = std::pin::pin!(engine.work(&there, &never));
    assert!(
        tokio::time::timeout(STALLS_AFTER, working.as_mut())
            .await
            .is_err(),
        "it has not stalled yet"
    );
    tokio::time::timeout(FOUND_WITHIN, working)
        .await
        .expect("a stall is found");
    let said = there.trouble().expect("a stall is trouble");
    assert!(
        said.starts_with("the job job-1 (yield), held since 20")
            && said.contains(", has shown no activity since 20")
            && said.ends_with(" ms, past 900000 ms"),
        "{said}"
    );
    let [failed] = &ends(&rig, "failed")[..] else {
        panic!("it fails once")
    };
    assert_eq!(
        (&failed["jobId"], &failed["error"], &failed["failureClass"]),
        (
            &json!("job-1"),
            &json!(worker_messages_errors_job_stalled("15")),
            &json!("transient")
        )
    );
    assert_eq!(claims(&rig), 1);
}

#[tokio::test(start_paused = true)]
async fn an_engine_that_holds_nothing_is_never_stalled() {
    let rig = knowledge_base();
    let engine = engine(&rig, &Model::finding(&[]), marks("highlighting"));
    let (there, stopping) = (at(&rig), CancellationToken::new());
    let mut working = std::pin::pin!(engine.work(&there, &stopping));
    let an_hour = Duration::from_secs(3600);
    assert!(
        tokio::time::timeout(an_hour, working.as_mut())
            .await
            .is_err()
    );
    stopping.cancel();
    before_long(working).await;
    assert_eq!(there.trouble(), None);
}

#[tokio::test(start_paused = true)]
async fn what_a_job_is_done_with_is_said_of_the_job_and_not_in_what_it_makes() {
    let rig = knowledge_base();
    rig.queue(marking("job-1", "highlighting"));
    let engine = engine(
        &rig,
        &Model::finding(&["the first program"]),
        marks("highlighting"),
    );
    let meanwhile = async {
        a_little_passes().await;
        let [(_, annotations)] = &rig.commits()[..] else {
            panic!("one batch is committed")
        };
        annotations.iter().for_each(says_nothing_of_its_making);
        let done_with = [json!([{
            "name": "a-model", "provider": "ollama", "settings": { "temperature": 0 },
        }])];
        for channel in ["mark:commit", "job:settle"] {
            assert_eq!(rig.instruments(channel), done_with, "{channel}");
        }
        let health = serde_json::to_value(engine.health()).expect("it is written");
        assert_eq!(
            (
                &health["engine"],
                &health["jobs"],
                &health["jobsCompleted"],
                &health["activeJob"]
            ),
            (
                &json!({ "provider": "ollama", "model": "a-model" }),
                &json!([marks("highlighting")]),
                &json!(1),
                &Value::Null
            )
        );
    };
    worked(&engine, &at(&rig), meanwhile).await;
}

#[tokio::test(start_paused = true)]
async fn each_generation_says_the_settings_it_was_itself_done_with() {
    let rig = knowledge_base();
    for (id, temperature, max_tokens) in [("job-1", 0.2, 300), ("job-2", 0.4, 120)] {
        rig.queue(generating_with(id, |params| {
            params.insert("temperature".to_owned(), json!(temperature));
            params.insert("maxTokens".to_owned(), json!(max_tokens));
        }));
    }
    let engine = engine(&rig, &Model::finding(&[]), generations());
    let meanwhile = async {
        a_little_passes().await;
    };
    worked(&engine, &at(&rig), meanwhile).await;

    let each = [
        json!([{
            "name": "a-model", "provider": "ollama",
            "settings": { "temperature": 0.2, "maxTokens": 300 },
        }]),
        json!([{
            "name": "a-model", "provider": "ollama",
            "settings": { "temperature": 0.4, "maxTokens": 120 },
        }]),
    ];
    assert_eq!(rig.instruments("job:settle"), each);
    let uploads: Vec<Value> = rig
        .content
        .calls()
        .into_iter()
        .filter_map(|call| match call {
            ContentCall::PutBinary { request, .. } => Some(json!(request.instrument)),
            _ => None,
        })
        .collect();
    assert_eq!(uploads, each);
}

/// What it does a job with is its programs, on every message that says it, and
/// it has no engine to name (W8, H1).
#[tokio::test(start_paused = true)]
async fn an_engine_that_reads_files_claims_the_jobs_for_the_text_of_each_type_it_reads() {
    let rig = Rig::of_pdf();
    rig.queue(generating("job-1"));
    rig.queue(giving_text("job-2"));
    let read = json!({
        "kind": "extracted", "method": "pdf-text-layer", "text": "alpha",
        "items": [{ "start": 0, "end": 5, "page": 1, "x": 72, "y": 720, "width": 40, "height": 12 }],
    });
    let read = serde_json::from_value(read).expect("an outcome");
    let engine = reader(&rig);
    let there = with_readers(&rig, Arc::new(ScriptedTexts::of([read])));
    worked(&engine, &there, a_little_passes()).await;

    // It has no engine to name, and no limits.
    let for_a_pdf_s_text = json!([{ "accepts": [texts()] }]);
    assert_eq!(lists(&rig), [for_a_pdf_s_text.clone(), for_a_pdf_s_text]);
    assert_eq!(ended(&rig, "completed"), ["job-2"]);
    assert_eq!(rig.texts().len(), 1);
    assert_eq!(rig.instruments("job:settle"), [both_programs()]);
    let health = serde_json::to_value(engine.health()).expect("it is written");
    assert_eq!(health.get("engine"), None);
    assert_eq!(health["jobs"], json!([texts()]));
    assert_eq!(health["jobsCompleted"], 1);
}

/// The queue holds a job for neither, one for each, and hands each engine its
/// own.
#[tokio::test(start_paused = true)]
async fn each_engine_of_one_stream_claims_with_its_own_filters() {
    let rig = knowledge_base();
    rig.queue(marking("job-linking", "linking"));
    rig.queue(marking("job-commenting", "commenting"));
    rig.queue(marking("job-highlighting", "highlighting"));
    let model = Model::finding(&[]);
    let highlighter = engine(&rig, &model, marks("highlighting"));
    let commenter = engine(&rig, &model, marks("commenting"));
    let (there, stopping) = (at(&rig), CancellationToken::new());
    let stop = async {
        a_little_passes().await;
        let mut done = ended(&rig, "completed");
        done.sort();
        assert_eq!(done, ["job-commenting", "job-highlighting"]);
        assert_eq!(highlighter.health().jobs_completed, 1);
        assert_eq!(commenter.health().jobs_completed, 1);
        stopping.cancel();
    };
    before_long(async {
        tokio::join!(
            highlighter.work(&there, &stopping),
            commenter.work(&there, &stopping),
            stop
        )
    })
    .await;
    assert_eq!(there.trouble(), None);
}

#[tokio::test(start_paused = true)]
async fn a_stream_that_ends_with_nothing_told_to_stop_is_trouble() {
    let rig = knowledge_base();
    let engine = engine(&rig, &Model::finding(&[]), marks("highlighting"));
    let (there, never) = (at(&rig), CancellationToken::new());
    let ending = async {
        a_little_passes().await;
        rig.client.transport().close().await;
    };
    before_long(async { tokio::join!(engine.work(&there, &never), ending) }).await;
    lost_its_stream(&there);
}

/// What the job would send next, no reply could come to.
#[tokio::test(start_paused = true)]
async fn a_stream_that_ends_while_a_job_is_held_ends_its_work() {
    let rig = knowledge_base();
    rig.queue(marking("job-1", "highlighting"));
    let model = Model::silent();
    let engine = engine(&rig, &model, marks("highlighting"));
    let (there, never) = (at(&rig), CancellationToken::new());
    let ending = async {
        model.asked(1).await;
        rig.client.transport().close().await;
    };
    let working = async { tokio::join!(engine.work(&there, &never), ending) };
    tokio::time::timeout(BEFORE_LONG, working)
        .await
        .expect("it ends");
    lost_its_stream(&there);
}

#[tokio::test(start_paused = true)]
async fn told_to_stop_an_engine_gives_back_the_job_it_holds_and_claims_no_other() {
    let rig = knowledge_base();
    rig.queue(marking("job-1", "highlighting"));
    rig.queue(marking("job-2", "highlighting"));
    let model = Model::silent();
    let engine = engine(&rig, &model, marks("highlighting"));
    worked(&engine, &at(&rig), model.asked(1)).await;
    a_little_passes().await;
    assert_eq!(ended(&rig, "released"), ["job-1"]);
    assert_eq!(rig.sent("job:settle").len(), 1);
    assert_eq!(claims(&rig), 1);
}

/// It has a list for each thing it says: which jobs it takes, and that it
/// takes no more.
#[tokio::test(start_paused = true)]
async fn told_to_stop_an_engine_that_holds_nothing_says_once_that_it_takes_no_more() {
    let rig = Rig::of_pdf();
    let engine = reader(&rig);
    worked(&engine, &at(&rig), a_little_passes()).await;
    a_little_passes().await;
    let lists = rig.sent("job:register-workers");
    let ids: Vec<bool> = lists
        .iter()
        .map(|list| list["workers"][0].get("id").is_some())
        .collect();
    assert_eq!(ids, [true, false]);
}

// ── what an engine says its model takes and writes (M1 to M4) ───────────

/// The list of an engine for highlighting, without its limits and with them.
fn highlighter(limits: bool) -> Value {
    let mut worker = json!({
        "accepts": [marks("highlighting")],
        "engine": { "provider": "ollama", "model": "a-model" },
    });
    if limits {
        worker["limits"] = json!(window(8192).wire);
    }
    json!([worker])
}

#[tokio::test(start_paused = true)]
async fn an_engine_is_listed_at_once_and_again_with_its_limits_once_they_are_known() {
    let rig = knowledge_base();
    let model = Model::finding(&[]);
    let engine = engine(&rig, &model, marks("highlighting"));
    let meanwhile = async {
        a_little_passes().await;
        assert_eq!(lists(&rig), [highlighter(false), highlighter(true)]);
        assert_eq!(model.limits_asked(), 1);
    };
    worked(&engine, &at(&rig), meanwhile).await;
}

#[tokio::test(start_paused = true)]
async fn limits_a_provider_does_not_tell_are_asked_for_again_only_as_the_stream_opens_again() {
    logging();
    let rig = knowledge_base();
    let model = Model::telling_later(untold());
    let engine = engine(&rig, &model, marks("highlighting"));
    let meanwhile = async {
        tokio::time::sleep(Duration::from_secs(3)).await;
        assert_eq!((model.limits_asked(), lists(&rig).len()), (1, 1));
        rig.transport.set_state(ConnectionState::Reconnecting);
        a_little_passes().await;
        assert_eq!(model.limits_asked(), 1);
        rig.transport.set_state(ConnectionState::Open);
        a_little_passes().await;
        assert_eq!(model.limits_asked(), 2);
        assert_eq!(lists(&rig).last(), Some(&highlighter(true)));
    };
    worked(&engine, &at(&rig), meanwhile).await;
}

fn untold() -> InferenceError {
    let why = "the provider did not say".to_owned();
    InferenceError::LimitsUnstated(LimitsUnstatedError::new(why))
}

#[test]
fn that_a_provider_did_not_tell_its_limits_is_said_once_in_the_log() {
    let test = "engine::limits_a_provider_does_not_tell_are_asked_for_again_only_as_the_stream_opens_again";
    let lines = said(test, "limits-unlearned");
    let [line] = &lines[..] else {
        panic!("one line: {lines:?}")
    };
    assert_eq!(line["engine"], json!("ollama a-model"));
}

/// What a job asked for itself is kept, and nobody else asks for it.
#[tokio::test(start_paused = true)]
async fn what_a_job_learns_of_its_engine_s_limits_is_what_the_engine_is_listed_with() {
    let rig = knowledge_base();
    let model = Model::telling_later(untold());
    let engine = engine(&rig, &model, marks("highlighting"));
    let meanwhile = async {
        a_little_passes().await;
        assert_eq!(lists(&rig), [highlighter(false)]);
        let job = marking("job-1", "highlighting");
        rig.queue(job.clone());
        rig.announce(&job);
        a_little_passes().await;
        assert_eq!(ended(&rig, "completed"), ["job-1"]);
        assert_eq!(model.limits_asked(), 2);
        assert_eq!(lists(&rig), [highlighter(false), highlighter(true)]);
    };
    worked(&engine, &at(&rig), meanwhile).await;
}

// ── from one life of the agent to the next ──────────────────────────────

#[tokio::test(start_paused = true)]
async fn an_end_one_life_could_not_say_is_said_in_the_next_before_anything_is_claimed() {
    let first = knowledge_base();
    first.queue(marking("job-1", "highlighting"));
    let _never_taken = first.hold("job:settle");
    let highlighter = listed(&Model::finding(&[]), marks("highlighting"));
    let (there, never) = (at(&first), CancellationToken::new());
    let losing = async {
        a_little_passes().await;
        first.client.close().await;
    };
    let engine = highlighter.at_work(&first.client);
    before_long(async { tokio::join!(engine.work(&there, &never), losing) }).await;
    lost_its_stream(&there);
    assert_eq!(first.sent("job:settle"), [] as [Value; 0]);
    drop(engine);

    let next = knowledge_base();
    let engine = highlighter.at_work(&next.client);
    worked(&engine, &at(&next), a_little_passes()).await;
    let said = sequence(&next);
    let at_first = |channel: &str| said.iter().position(|sent| sent == channel);
    assert_eq!(ended(&next, "completed"), ["job-1"]);
    assert!(at_first("job:settle") < at_first("job:claim"), "{said:?}");
}
