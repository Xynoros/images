//! One life of the agent at a knowledge base: what its stream names, what it
//! says and answers there, and what ends its work.

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Duration;

use serde_json::json;
use tokio::time::{Instant, sleep};
use tokio_util::sync::CancellationToken;
use xynolog::service_texts::worker_messages_errors_base_in_trouble;
use xynolog::timing::JOB_CLAIM_TIMEOUT;
use xynolog_http_transport::agent::AgentSignInError;
use xynolog_http_transport::service_account::SignInError;
use xynolog_worker_jobs::testing::{Rig, window};

use crate::agent::{channels, unsigned, work};
use crate::engine::EngineAtWork;
use crate::testing::texts;
use crate::tests::{
    Model, a_little_passes, at, before_long, ended, ends, engine, knowledge_base, lists, marking,
    marks, reader, sequence,
};
use crate::unserved::Unserved;

/// Two engines of the agent, one for highlighting and one for commenting.
fn two_engines(rig: &Rig, models: [&Arc<Model>; 2]) -> Vec<Arc<EngineAtWork<Model>>> {
    let [highlighter, commenter] = models;
    vec![
        engine(rig, highlighter, marks("highlighting")),
        engine(rig, commenter, marks("commenting")),
    ]
}

/// The reply channels of every operation a client can ask reach every stream
/// that names them: a worker names its own.
#[test]
fn the_agent_s_stream_names_the_replies_it_awaits_and_the_one_broadcast_it_reads() {
    let named = channels();
    let each_once: BTreeSet<&str> = named.iter().copied().collect();
    assert_eq!(each_once.len(), named.len(), "{named:?}");
    assert_eq!(
        each_once,
        BTreeSet::from([
            "browse:annotation-failed",
            "browse:annotation-result",
            "browse:resource-failed",
            "browse:resource-result",
            "job:announce",
            "job:claim-failed",
            "job:claimed",
            "job:list-failed",
            "job:list-result",
            "job:register-workers-failed",
            "job:register-workers-ok",
            "job:settle-failed",
            "job:settle-ok",
            "job:status-failed",
            "job:status-result",
            "mark:commit-failed",
            "mark:commit-ok",
        ])
    );
}

/// What the agent is called is its issuer's to say, and not its own (G5).
#[tokio::test(start_paused = true)]
async fn before_a_job_is_handed_over_each_engine_is_listed_and_claims_and_nothing_else_is_sent() {
    let rig = knowledge_base();
    let models = [Model::called("model-1"), Model::called("model-2")];
    let mut engines = two_engines(&rig, [&models[0], &models[1]]);
    engines.insert(1, reader(&rig));
    let (there, stopping) = (at(&rig), CancellationToken::new());
    let stop = async {
        a_little_passes().await;
        let sent = sequence(&rig);
        assert_eq!(sent[0], "job:register-workers");
        assert_eq!(sent.iter().filter(|sent| *sent == "job:claim").count(), 3);
        let others: BTreeSet<&String> = sent.iter().collect();
        assert_eq!(others.len(), 2, "{sent:?}");
        // All of them are one client's, in one list. One that reads files has no model, and so no limits (M1).
        let last = lists(&rig).pop().expect("a list");
        let engine = |model| json!({ "provider": "ollama", "model": model });
        let limits = window(8192).wire;
        assert_eq!(
            last,
            json!([
                { "accepts": [marks("highlighting")], "engine": engine("model-1"), "limits": limits },
                { "accepts": [texts()] },
                { "accepts": [marks("commenting")], "engine": engine("model-2"), "limits": limits },
            ])
        );
        stopping.cancel();
    };
    let working = async { tokio::join!(work(&there, &engines, &stopping), stop) };
    assert_eq!(before_long(working).await.0, Ok(()));
}

#[tokio::test(start_paused = true)]
async fn trouble_ends_every_engine_s_work_each_failing_the_job_it_holds_first() {
    let (rig, engines) = with_a_job_each(&Model::silent(), &Model::silent());
    let (there, never) = (at(&rig), CancellationToken::new());
    let stalling = async {
        sleep(Duration::from_secs(1)).await;
        there.meets_trouble("the job job-2 has stalled");
    };
    let working = async { tokio::join!(work(&there, &engines, &never), stalling) };
    let (over, ()) = before_long(working).await;
    let why = "the job job-2 has stalled";
    assert_eq!(over, Err(Unserved::Trouble(why.to_owned())));
    let mut failed = ended(&rig, "failed");
    failed.sort();
    assert_eq!(failed, ["job-1", "job-2"]);
    for failure in ends(&rig, "failed") {
        assert_eq!(
            failure["error"],
            worker_messages_errors_base_in_trouble(why)
        );
        assert_eq!(failure["failureClass"], "transient");
    }
    let told = rig.transport.emitted().len();
    a_little_passes().await;
    assert_eq!(rig.transport.emitted().len(), told);
    assert!(!never.is_cancelled());
}

/// The queue is given no longer to answer it than to answer a claim, and what
/// it did not answer is said in the agent's next life.
#[tokio::test(start_paused = true)]
async fn trouble_waits_no_longer_for_the_queue_to_answer_than_a_claim_does() {
    let (rig, engines) = with_a_job_each(&Model::silent(), &Model::silent());
    let _never_taken = rig.hold("job:settle");
    let (there, never) = (at(&rig), CancellationToken::new());
    let troubling = async {
        sleep(Duration::from_secs(1)).await;
        there.meets_trouble("why");
        Instant::now()
    };
    let (over, met) = tokio::join!(work(&there, &engines, &never), troubling);
    assert_eq!(over, Err(Unserved::Trouble("why".to_owned())));
    let waited = met.elapsed();
    assert!(
        waited >= JOB_CLAIM_TIMEOUT && waited < JOB_CLAIM_TIMEOUT + Duration::from_secs(1),
        "{waited:?}"
    );
}

/// A job for each of the two engines, whose models are `highlighter` and
/// `commenter`.
fn with_a_job_each(
    highlighter: &Arc<Model>,
    commenter: &Arc<Model>,
) -> (Rig, Vec<Arc<EngineAtWork<Model>>>) {
    let rig = knowledge_base();
    rig.queue(marking("job-1", "highlighting"));
    rig.queue(marking("job-2", "commenting"));
    let engines = two_engines(&rig, [highlighter, commenter]);
    (rig, engines)
}

#[tokio::test(start_paused = true)]
async fn told_to_stop_every_engine_gives_back_the_job_it_holds_before_the_agent_s_work_is_over() {
    let model = Model::silent();
    let (rig, engines) = with_a_job_each(&model, &model);
    let (there, stopping) = (at(&rig), CancellationToken::new());
    let stop = async {
        model.asked(2).await;
        stopping.cancel();
    };
    let working = async { tokio::join!(work(&there, &engines, &stopping), stop) };
    assert_eq!(before_long(working).await.0, Ok(()));
    let mut given_back = ended(&rig, "released");
    given_back.sort();
    assert_eq!(given_back, ["job-1", "job-2"]);
}

/// A row for each way the SDK says a sign-in failed, and which it is by the
/// rule the SDK's own renewal goes by.
#[test]
fn a_sign_in_the_refresh_rule_would_not_try_again_is_a_refusal_and_any_other_is_trouble() {
    let issuer = |status| {
        AgentSignInError::SignIn(SignInError::Refused {
            status,
            message: format!("the issuer answered HTTP {status}"),
        })
    };
    let unanswered = || "it got no answer".to_owned();
    let refused = [
        issuer(401),
        issuer(404),
        AgentSignInError::SignIn(SignInError::Malformed("no token".to_owned())),
        AgentSignInError::Refused { status: 403 },
        AgentSignInError::CredentialRefused { status: 401 },
        AgentSignInError::Malformed("no agent".to_owned()),
    ];
    for failure in refused {
        assert_eq!(unsigned(&failure), Unserved::Refused(failure.to_string()));
    }
    let trouble = [
        issuer(503),
        AgentSignInError::SignIn(SignInError::Unreachable(unanswered())),
        AgentSignInError::Refused { status: 429 },
        AgentSignInError::Refused { status: 502 },
        AgentSignInError::Unreachable(unanswered()),
    ];
    for failure in trouble {
        assert_eq!(unsigned(&failure), Unserved::Trouble(failure.to_string()));
    }
}
