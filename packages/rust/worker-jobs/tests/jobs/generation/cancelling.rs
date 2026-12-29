//! A `yield` job somebody asks to stop is let go of before it uploads: once
//! its model has answered, and once a compile has ended. It never stops inside
//! either. One that has uploaded runs to its end, unless its service is to
//! stop: it is done then with what it uploaded.

use std::time::Duration;

use serde_json::json;
use tokio::time::{Instant, sleep, timeout};
use tokio_util::sync::CancellationToken;
use xynolog::timing::INFERENCE_HEARTBEAT;
use xynolog_pdf_text::scripted::ScriptedTexts;
use xynolog_worker_jobs::work::Stood;

use super::compiler::Compiler;
use super::made::{DoesYieldJobs, NEW, finding_no_text, generating, job, pdf_job};
use super::writer::Writer;
use xynolog_worker_jobs::testing::Rig;

const BROKEN: &str = "#let broken = [unclosed";

#[tokio::test(start_paused = true)]
async fn a_job_asked_to_stop_by_the_time_its_model_has_answered_makes_nothing_of_the_answer_and_reports_nothing_more()
 {
    // Q3 and Q5.
    let rig = Rig::for_a_job();
    let stop = rig.stopper();
    let writer = Writer::answering(move |_| {
        // It arrives while the generation is under way, and does not end it (Q4).
        stop();
        ("A claim. [[res-source]]".to_owned(), "end_turn")
    });

    let made = rig.written(job(json!({ "cite": true })), &writer).await;

    made.was_released();
    assert_eq!((writer.asked().len(), writer.unanswered()), (1, 0));
    assert_eq!(rig.reports(), [generating()]);
    assert!(rig.uploads().is_empty());
    assert_eq!(rig.commits(), []);
}

#[tokio::test(start_paused = true)]
async fn a_job_asked_to_stop_says_where_it_stands_until_its_model_has_answered_and_nothing_after() {
    // F9, Q4 and Q5.
    let rig = Rig::for_a_job();
    let stop = rig.stopper();
    let writer = Writer::answering(move |_| {
        stop();
        ("A claim.".to_owned(), "end_turn")
    })
    .with(|writer| writer.takes = 2 * INFERENCE_HEARTBEAT + Duration::from_secs(1));

    let made = rig.written(job(json!({})), &writer).await;

    made.was_released();
    assert_eq!(writer.unanswered(), 0);
    assert_eq!(rig.reports(), [generating(), generating(), generating()]);
    assert!(rig.uploads().is_empty());
}

#[tokio::test]
async fn a_job_for_a_pdf_asked_to_stop_while_its_model_writes_compiles_nothing_of_that_answer_be_it_the_first_or_a_repair()
 {
    for stopped_on in [1, 2] {
        let rig = Rig::for_a_job();
        let stop = rig.stopper();
        let writer = Writer::answering(move |nth| {
            if nth + 1 == stopped_on {
                stop();
            }
            (BROKEN.to_owned(), "end_turn")
        });
        let compiler = Compiler::recording();

        let made = rig.compiled(pdf_job(json!({})), &writer, &compiler).await;

        made.was_released();
        assert_eq!(
            (writer.asked().len(), compiler.sources().len()),
            (stopped_on, stopped_on - 1)
        );
        assert_eq!(rig.reports(), [generating()]);
    }
}

#[tokio::test]
async fn a_job_asked_to_stop_while_its_source_compiles_stops_once_the_compile_has_ended() {
    // Whatever came of the compile: no repair is asked for, no marked source is compiled, and nothing is uploaded.
    for (written, stop_reason, compiles) in [
        (BROKEN, "end_turn", 1),
        (BROKEN, "max_tokens", 1),
        ("= Title", "end_turn", 1),
        ("Tea is hot, says [[ctx-9]].", "end_turn", 1),
        ("Tea is hot, says [[ctx-9]].", "end_turn", 2),
    ] {
        let rig = Rig::for_a_job();
        let writer = Writer::stopped_for(stop_reason, written);
        let compiler = Compiler::recording();
        compiler.hold(compiles - 1);
        let (_claims, held) = rig.yielding(pdf_job(json!({ "cite": true }))).await;
        let readers = finding_no_text();
        let stopping = async {
            while compiler.sources().len() < compiles {
                sleep(Duration::from_millis(1)).await;
            }
            rig.asked_to_stop(held.cancelled()).await;
            compiler.let_go(compiles - 1);
        };

        let (made, ()) = timeout(Duration::from_secs(20), async {
            tokio::join!(rig.generated(&held, &writer, &compiler, &readers), stopping)
        })
        .await
        .expect("the job compiles its source, and the compile is let go");

        made.was_released();
        assert_eq!(compiler.sources().len(), compiles, "{written}");
        assert_eq!(writer.asked().len(), 1);
        assert_eq!(rig.reports(), [generating()]);
        assert!(rig.uploads().is_empty());
    }
}

#[tokio::test(start_paused = true)]
async fn a_job_asked_to_stop_once_it_has_uploaded_runs_to_its_end() {
    // Q3: it is done as it would have been. Word arrives while its citation is with the record.
    let rig = Rig::for_a_job();
    rig.stop_as_it_commits();
    let writer = Writer::writing(&["[[ctx-9: Tea is hot]]."]);
    let made = rig.written(job(json!({ "cite": true })), &writer).await;
    assert_eq!(made.result()["citations"], 1);
    let commits = rig.commits();
    let resources: Vec<&str> = commits.iter().map(|(on, _)| on.as_str()).collect();
    assert_eq!(resources, [NEW]);
}

// ── a service that is to stop ───────────────────────────────────────────

#[tokio::test(start_paused = true)]
async fn a_job_whose_service_is_to_stop_is_done_with_what_it_uploaded_and_cites_nothing_more() {
    // P2. Its citation is with the record, which takes none.
    let rig = Rig::for_a_job();
    let _take = rig.hold("mark:commit");
    let writer = Writer::writing(&["[[ctx-9: Tea is hot]], and [[ctx-9: ice is cold]]."]);
    let (compiler, readers) = (Compiler::recording(), finding_no_text());
    let (_claims, held) = rig.yielding(job(json!({ "cite": true }))).await;
    let (stopping, stood) = (CancellationToken::new(), Stood::of(held.record()));
    let (made, ()) = tokio::join!(
        rig.generated_until(&stopping, &stood, &held, &writer, &compiler, &readers),
        async {
            sleep(Duration::from_secs(1)).await;
            assert!(stood.has_sent());
            stopping.cancel();
        }
    );
    assert_eq!(
        made.result(),
        json!({ "truncated": false, "citations": 0, "citationsDropped": 2 })
    );
}

#[tokio::test]
async fn a_pdf_that_was_uploaded_is_given_no_text_once_its_service_is_to_stop() {
    // P2. Its text would take a minute.
    let rig = Rig::for_a_job();
    let writer = Writer::writing(&["It is [[ctx-9: old]] today."]);
    let compiler = Compiler::recording();
    let readers = ScriptedTexts::default().taking(Duration::from_secs(60));
    let (_claims, held) = rig.yielding(pdf_job(json!({ "cite": true }))).await;
    let (stopping, stood) = (CancellationToken::new(), Stood::of(held.record()));
    let began = Instant::now();
    let (made, ()) = tokio::join!(
        rig.generated_until(&stopping, &stood, &held, &writer, &compiler, &readers),
        async {
            while readers.handed().is_empty() {
                sleep(Duration::from_millis(1)).await;
            }
            stopping.cancel();
        }
    );
    assert_eq!(
        made.result(),
        json!({ "truncated": false, "citations": 0, "citationsDropped": 1 })
    );
    assert!(began.elapsed() < Duration::from_secs(60));
    assert!(rig.texts().is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_job_has_sent_what_it_makes_from_when_its_upload_begins_and_not_before() {
    let rig = Rig::for_a_job();
    let (_claims, held) = rig.yielding(job(json!({}))).await;
    let (never, stood) = (CancellationToken::new(), Stood::of(held.record()));
    let writer = Writer::writing(&["Body."]).with(|writer| writer.takes = Duration::from_secs(2));
    let (compiler, readers) = (Compiler::recording(), finding_no_text());
    let (made, ()) = tokio::join!(
        rig.generated_until(&never, &stood, &held, &writer, &compiler, &readers),
        async {
            sleep(Duration::from_secs(1)).await;
            assert!(!stood.has_sent());
        }
    );
    made.result();
    assert!(stood.has_sent());
}
