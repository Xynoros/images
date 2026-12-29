//! How large a job can get (JOBS.md § The job record): a job that was admitted
//! can be told of in every message about it, whatever its holder says, and
//! what an honest holder has to say of it is all kept.

mod support;

use serde_json::{Map, Value, json};
use std::time::Duration;
use support::{ALICE, BOB, PROGRESS_EVERY, World, frame, status};
use tokio::time::sleep;
use xynolog::service_texts::dispatcher_messages_refusals_job_too_large;
use xynolog::testing::as_id;
use xynolog::types::{JobAnnouncement, JobRecord};
use xynolog_core::spec::problems;
use xynolog_dispatcher_handlers::handlers::Reply;
use xynolog_dispatcher_handlers::room::at_its_largest;

/// The largest count a message holds.
const MOST: u64 = 9_007_199_254_740_991;

/// The longest name a resource may have, each of its characters written as six.
fn longest_name() -> String {
    let refused = |name: &str| problems("ResourceUpload/properties/name", &json!(name)).is_some();
    let longest = "\u{1}".repeat(1024);
    assert!(!refused(&longest), "a resource may have this name");
    assert!(
        refused(&format!("{longest}\u{1}")),
        "and none that is longer"
    );
    longest
}

/// A job that waits, of this type and with these parameters.
fn waiting(job_type: &str, params: Value) -> JobRecord {
    let mut record = json!({
        "job": {
            "status": "pending",
            "metadata": {
                "id": "job-0123456789abcdef0123456789abcdef", "type": job_type, "userId": ALICE,
                "created": "2026-10-02T00:00:00.000Z", "revision": 1, "retryCount": 0, "maxRetries": 1,
            },
            "params": { "resourceId": "res-1" },
        },
        "events": 0,
    });
    for (name, value) in params.as_object().expect("parameters") {
        record["job"]["params"][name] = value.clone();
    }
    serde_json::from_value(record).expect("a job's record")
}

/// A job of each kind, and the units it is finished in: some that are short,
/// one that is long, and one whose every character is written as six.
fn jobs() -> Vec<(JobRecord, Vec<String>)> {
    let mut units: Vec<String> = (0..60).map(|n| format!("Unit {n}")).collect();
    units.extend(["long ".repeat(12_000), "\u{1}".repeat(300)]);
    let of_one = vec!["highlighting".to_owned()];
    vec![
        (
            waiting("mark", json!({ "motivation": "highlighting" })),
            of_one,
        ),
        (
            waiting(
                "mark",
                json!({ "motivation": "linking", "entityTypes": units }),
            ),
            units.clone(),
        ),
        (
            waiting(
                "mark",
                json!({ "motivation": "tagging", "schemaId": "s", "categories": units }),
            ),
            units,
        ),
        (
            waiting(
                "yield",
                json!({ "yields": "resource", "title": "T", "storageUri": "file://a.md" }),
            ),
            Vec::new(),
        ),
    ]
}

/// A dispatcher whose messages may be as large as this job was admitted for,
/// and no larger; and Bob, who has the job.
struct Held {
    w: World,
    id: String,
    largest: usize,
}

impl Held {
    async fn of(record: &JobRecord) -> Held {
        let largest = at_its_largest(record);
        let w = World::carrying(largest);
        w.queue.has(record.clone());
        let held = Held {
            w,
            id: "job-0123456789abcdef0123456789abcdef".to_owned(),
            largest,
        };
        held.sent("job:take", json!({ "lastAttempt": 0 })).await;
        held
    }

    fn of_the_job(&self, mut payload: Value) -> Value {
        payload["jobId"] = json!(self.id);
        payload["_userId"] = json!(BOB);
        payload
    }

    /// What a request of Bob's is answered, which a message can carry.
    async fn sent(&self, channel: &str, payload: Value) -> Reply {
        let owed = self
            .w
            .handlers
            .take_in(frame(channel, self.of_the_job(payload)));
        let reply = owed.await.expect("a request is answered");
        assert!(reply.fits(self.largest), "the answer to a {channel}");
        reply
    }

    async fn job(&self) -> Value {
        let mut answer = self.sent("job:status-requested", json!({})).await.payload;
        answer.remove("response").expect("the job")
    }

    /// Say `progress`, once it is time for one, and whether it was recorded.
    async fn reports(&self, progress: &Value) -> bool {
        sleep(PROGRESS_EVERY + Duration::from_millis(1)).await;
        let report = json!({ "attempt": 1, "progress": progress });
        self.w
            .tells(BOB, "job:report-progress", report_of(self, report))
            .await;
        self.job().await["progress"] == *progress
    }

    async fn checkpoints(&self, units: &[String], cursors: &Value) {
        let of = json!({ "attempt": 1, "completedUnits": units, "unitCursors": cursors });
        self.w
            .tells(BOB, "job:checkpoint", report_of(self, of))
            .await;
    }

    /// Every message that carries the job as it stands can be sent.
    async fn is_told_of(&self, after: &str) {
        let job = self.w.queue.record(&self.id).job;
        if status(&job) == "running" {
            // The answer that carries the most: to its holder, with all that is for them alone.
            self.sent("job:take", json!({ "lastAttempt": 0 })).await;
        }
        self.job().await;
        let announced = JobAnnouncement {
            job: Some(job),
            ..JobAnnouncement::new(as_id(&self.id))
        };
        assert!(
            Reply::announcing(&announced).fits(self.largest),
            "announced after {after}"
        );
    }
}

fn report_of(held: &Held, mut said: Value) -> Value {
    said["jobId"] = json!(held.id);
    said
}

/// A cursor whose every number is as long as one gets.
fn cursor() -> Value {
    json!({ "next": MOST, "size": MOST, "found": MOST, "emitted": MOST, "errors": MOST })
}

/// The most the Worker says of its progress: every unit finished and
/// under-reported, and the longest in hand.
fn whole_progress(units: &[String]) -> Value {
    let longest = units
        .iter()
        .max_by_key(|unit| json!(unit).to_string().len());
    let finished: Vec<Value> = units
        .iter()
        .map(|unit| {
            json!({
                "value": unit, "foundCount": MOST, "persistedCount": MOST,
                "underReported": { "pieces": MOST, "found": MOST, "counted": MOST },
            })
        })
        .collect();
    let mut progress = json!({
        "percentage": 99, "processed": MOST, "total": MOST, "entitiesFound": MOST,
        "entitiesExpected": MOST, "entitiesEmitted": MOST, "completedItems": finished,
    });
    if let Some(longest) = longest {
        progress["message"] = json!({ "code": "detecting-entities", "entityType": longest });
        progress["current"] = json!({ "kind": "entity-type", "value": longest });
    }
    progress
}

/// The most a mark job's result says: how much was found for each unit.
fn whole_result(units: &[String]) -> Value {
    let found: Map<String, Value> = units
        .iter()
        .map(|unit| (unit.clone(), json!(MOST)))
        .collect();
    json!({
        "found": MOST, "errors": MOST, "byCategory": found,
        "underReportedPieces": MOST, "uncheckedPieces": MOST,
    })
}

/// The longest of the things `of` a length that `is_taken`.
async fn longest_taken(is_taken: impl AsyncFn(usize) -> bool) -> usize {
    let (mut taken, mut not) = (0, 1 << 22);
    assert!(!is_taken(not).await, "there is a longest");
    while not - taken > 1 {
        let between = usize::midpoint(taken, not);
        if is_taken(between).await {
            taken = between;
        } else {
            not = between;
        }
    }
    taken
}

/// Whatever is said, by whoever has the job and however much of it: what they
/// have finished, how far they are, how it ended and why.
#[tokio::test(start_paused = true)]
async fn a_job_that_was_admitted_can_be_told_of_whatever_its_holder_says() {
    for (record, units) in jobs() {
        // Each way there is to say a text of any length in a report.
        let ways: [fn(String) -> Value; 3] = [
            |text| json!({ "percentage": 1, "current": { "kind": "category", "value": text } }),
            |text| json!({ "percentage": 1, "message": { "code": "detecting-entities", "entityType": text } }),
            |text| json!({ "percentage": 1, "completedItems": [{ "value": text, "foundCount": 1 }] }),
        ];
        for way in ways {
            let held = Held::of(&record).await;
            let theirs: Map<String, Value> = units
                .iter()
                .cloned()
                .chain([" of nobody".repeat(100_000)])
                .map(|unit| (unit, cursor()))
                .collect();
            let named: Vec<String> = theirs.keys().cloned().collect();
            held.checkpoints(&named, &json!(theirs)).await;
            held.is_told_of("a checkpoint").await;

            let longest =
                longest_taken(async |length| held.reports(&way("x".repeat(length))).await).await;
            assert!(held.reports(&way("x".repeat(longest))).await);
            held.is_told_of("a report").await;

            let of_length = |length: usize| {
                let result = json!({ "found": 1, "byCategory": { "x".repeat(length): 1 } });
                json!({ "attempt": 1, "outcome": "completed", "result": result })
            };
            let is_taken = async |length| {
                // Asked of a job that is as far as this one, so that each is of one that is open.
                let other = Held::of(&record).await;
                let reply = other.sent("job:settle", of_length(length)).await;
                reply.payload.contains_key("response")
            };
            let is_mark = json!(record.job)["metadata"]["type"] == "mark";
            if is_mark {
                let longest = longest_taken(is_taken).await;
                held.sent("job:cancel-requested", json!({})).await;
                held.sent("job:settle", of_length(longest)).await;
            } else {
                let made = json!({ "resourceId": "res-made", "resourceName": longest_name() });
                held.w.records.has_made(&held.id, made);
                held.sent(
                    "job:settle",
                    json!({ "attempt": 1, "outcome": "failed", "error": "\u{1}".repeat(2000), "failureClass": "deterministic" }),
                )
                .await;
            }
            assert_ne!(held.job().await["status"], "running");
            held.is_told_of("its end").await;
        }
    }
}

/// A failure keeps the most beside the job that waits again.
#[tokio::test(start_paused = true)]
async fn a_job_that_failed_once_and_is_had_again_can_be_told_of() {
    for (record, units) in jobs() {
        let held = Held::of(&record).await;
        let cursors: Map<String, Value> =
            units.iter().map(|unit| (unit.clone(), cursor())).collect();
        let failed = json!({
            "attempt": 1, "outcome": "failed", "error": "\u{1}".repeat(2000),
            "completedUnits": units, "unitCursors": cursors,
        });
        held.sent("job:settle", failed).await;
        held.is_told_of("a failure").await;
        assert_eq!(
            held.job().await["metadata"].get("completedUnits"),
            (!units.is_empty()).then_some(&json!(units))
        );

        held.sent("job:take", json!({ "lastAttempt": 1 })).await;
        let again = json!({ "attempt": 2, "progress": whole_progress(&units) });
        held.w
            .tells(BOB, "job:report-progress", report_of(&held, again))
            .await;
        assert_eq!(held.job().await["progress"], whole_progress(&units));
        held.is_told_of("the next attempt's report").await;
    }
}

/// What is said of the job's own units is all kept, however many they are.
#[tokio::test(start_paused = true)]
async fn all_that_there_is_to_say_of_a_jobs_own_units_is_kept() {
    for (record, units) in jobs() {
        let held = Held::of(&record).await;
        let cursors: Map<String, Value> =
            units.iter().map(|unit| (unit.clone(), cursor())).collect();
        held.checkpoints(&units, &json!(cursors)).await;
        assert!(held.reports(&whole_progress(&units)).await);
        held.is_told_of("all of it").await;

        let job = held.job().await;
        if !units.is_empty() {
            assert_eq!(job["metadata"]["completedUnits"], json!(units));
            assert_eq!(job["metadata"]["unitCursors"], json!(cursors));
            let done =
                json!({ "attempt": 1, "outcome": "completed", "result": whole_result(&units) });
            held.sent("job:settle", done).await;
            assert_eq!(held.job().await["result"], whole_result(&units));
            held.is_told_of("its end").await;
        }
    }
}

/// A result that there is no room for ends nothing: its holder has the job
/// still, and can say another.
#[tokio::test(start_paused = true)]
async fn a_result_larger_than_the_job_has_room_for_is_refused_and_ends_nothing() {
    let (record, _) = jobs().remove(0);
    let held = Held::of(&record).await;
    let done = |result: Value| json!({ "attempt": 1, "outcome": "completed", "result": result });
    let too_large = json!({ "found": 1, "byCategory": { "x".repeat(20_000): 1 } });
    let refused = held.sent("job:settle", done(too_large)).await.payload;
    assert_eq!(
        refused["message"],
        dispatcher_messages_refusals_job_too_large()
    );
    assert_eq!(held.job().await["status"], "running");
    assert_eq!(held.w.records.log_of(&held.id), ["job:assigned"]);

    held.sent("job:settle", done(json!({ "found": 1 }))).await;
    assert_eq!(held.job().await["result"], json!({ "found": 1 }));
}

/// A report that waits for its turn and is too large is recorded with the end
/// no more than on its own.
#[tokio::test(start_paused = true)]
async fn a_report_larger_than_the_job_has_room_for_is_not_recorded_with_the_end_either() {
    let (record, _) = jobs().remove(0);
    let held = Held::of(&record).await;
    assert!(held.reports(&json!({ "percentage": 1 })).await);
    let too_large =
        json!({ "percentage": 2, "current": { "kind": "category", "value": "x".repeat(20_000) } });
    let report = report_of(&held, json!({ "attempt": 1, "progress": too_large }));
    held.w.tells(BOB, "job:report-progress", report).await;
    held.sent(
        "job:settle",
        json!({ "attempt": 1, "outcome": "completed" }),
    )
    .await;
    assert_eq!(held.job().await["progress"], json!({ "percentage": 1 }));
}

/// It leaves the one that waits for its turn as it is, and what is reported
/// next is recorded as soon as if it had not come.
#[tokio::test(start_paused = true)]
async fn a_report_larger_than_the_job_has_room_for_takes_the_place_of_none() {
    let (record, _) = jobs().remove(0);
    let held = Held::of(&record).await;
    let says = async |progress: Value| {
        let report = report_of(&held, json!({ "attempt": 1, "progress": progress }));
        held.w.tells(BOB, "job:report-progress", report).await;
    };
    let too_large = || json!({ "percentage": 1, "current": { "kind": "category", "value": "x".repeat(20_000) } });

    says(too_large()).await;
    says(json!({ "percentage": 2 })).await;
    assert_eq!(held.job().await["progress"], json!({ "percentage": 2 }));

    says(json!({ "percentage": 3 })).await;
    says(too_large()).await;
    sleep(PROGRESS_EVERY + Duration::from_millis(1)).await;
    assert_eq!(held.job().await["progress"], json!({ "percentage": 3 }));
}
