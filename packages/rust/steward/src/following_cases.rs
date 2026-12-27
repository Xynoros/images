//! The jobs the Steward holds, held to Protocol's cases of the SDKs' unit
//! that holds every job (JOBS.md § Following every job): what it asks the
//! queue for and when, and which copy of each job it has.
//!
//! The Steward keeps more than that unit does and says less, so of a case's
//! state the jobs alone are compared. It has no unit to dispose, none of one
//! resource, and no channel a worker speaks on.

use crate::steward::{Steward, channels};
use serde_json::{Map, Value, json};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;
use xynolog::channels::{Channel, JobListRequested};
use xynolog::testing::faulty_transport::FaultyTransport;
use xynolog::testing::kit::FaultAction;
use xynolog::timing::ClientTiming;
use xynolog::transport::Frame;
use xynolog::types::{BusFrame, ConnectionState};

/// So often that a case would see what a tick brought.
const TICK: Duration = Duration::from_millis(100);
/// Longer than any case.
const NEVER: Duration = Duration::from_secs(24 * 60 * 60);

fn table() -> Vec<Value> {
    let protocol = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../protocol");
    let text = std::fs::read_to_string(protocol.join("specs/src/client/state-units.json"))
        .expect("the table of the state units' cases");
    let mut table: Value = serde_json::from_str(&text).expect("it is JSON");
    let Value::Array(cases) = table["cases"].take() else {
        panic!("the table has no cases");
    };
    cases
}

/// Whether the case is of something the Steward has.
fn is_the_stewards(case: &Value) -> bool {
    let is_every = |step: &Value| step["dispose"].is_null();
    let of_a_worker =
        |step: &Value| !matches!(step["deliver"].as_str(), None | Some("job:announce"));
    let steps = case["steps"].as_array().expect("a case's steps");
    case["unit"] == "jobs"
        && case["made"]["unit"]["resourceId"].is_null()
        && steps.iter().all(is_every)
        && !steps.iter().any(of_a_worker)
}

struct Played {
    transport: FaultyTransport,
    steward: Arc<Steward>,
}

impl Played {
    /// The requests for the list of the jobs, in order.
    fn listed(&self) -> Vec<BusFrame> {
        let emitted = self.transport.emitted().into_iter();
        emitted
            .map(|frame| frame.bus_frame)
            .filter(|frame| frame.channel == JobListRequested::NAME)
            .collect()
    }

    fn deliver(&self, channel: &Value, correlation_id: Option<String>, payload: &Value) {
        self.transport.deliver(Frame {
            bus_frame: BusFrame {
                channel: channel.as_str().expect("a channel").to_owned(),
                correlation_id,
                payload: payload.as_object().expect("a payload").clone(),
                scope: None,
            },
            trace: None,
            stream_id: None,
        });
    }

    /// Each job held, by its id and revision, in the ids' order.
    fn held(&self) -> Vec<Value> {
        let known = self.steward.known();
        let jobs = known.jobs.ids().filter_map(|id| known.jobs.get(id));
        jobs.map(|job| json!([job.id, job.revision])).collect()
    }

    async fn step(&self, step: &Value) {
        let of = |name: &str| step.get(name).filter(|value| !value.is_null());
        if step == "settle" {
            settled().await;
        } else if let Some(channel) = of("deliver") {
            self.deliver(channel, None, &step["payload"]);
            settled().await;
        } else if of("answer").is_some() {
            let nth = step["nth"].as_u64().expect("which request") as usize;
            let asked = self.listed().swap_remove(nth);
            self.deliver(&step["reply"], asked.correlation_id, &step["payload"]);
        } else if of("reopen").is_some() {
            self.transport.set_state(ConnectionState::Reconnecting);
            settled().await;
            self.transport.set_state(ConnectionState::Open);
        } else if let Some(pass) = of("pass") {
            tokio::time::sleep(waited(pass)).await;
            settled().await;
        } else if of("sent").is_some() {
            let sent: Vec<Map<String, Value>> =
                self.listed().into_iter().map(|f| f.payload).collect();
            assert_eq!(
                json!(sent),
                step["payloads"],
                "what the queue was asked for"
            );
        } else if let Some(expect) = of("expect") {
            let jobs = expect["unit"]["state"]["jobs"].as_array();
            let mut jobs: Vec<Value> = jobs
                .expect("the state's jobs")
                .iter()
                .map(|job| json!([job["metadata"]["id"], job["metadata"]["revision"]]))
                .collect();
            jobs.sort_by_key(|job| job[0].to_string());
            assert_eq!(self.held(), jobs, "the jobs that are held");
        } else {
            panic!("no such step is known: {step}");
        }
    }
}

/// Let what is ready be done, and no time pass that a case would see.
async fn settled() {
    tokio::time::sleep(Duration::from_millis(1)).await;
}

fn waited(pass: &Value) -> Duration {
    let own = ClientTiming::default();
    let Some(named) = pass["timing"].as_str() else {
        return Duration::from_millis(pass.as_u64().expect("milliseconds"));
    };
    let timing = match named {
        "busRequestTimeoutMs" => own.bus_request_timeout,
        "jobAskAgainMs" => own.job_ask_again,
        other => panic!("no such wait is known: {other}"),
    };
    let times = pass["times"].as_u64().unwrap_or(1);
    let plus = pass["plusMs"].as_i64().unwrap_or(0);
    let ms = timing.as_millis() as i64 * times as i64 + plus;
    Duration::from_millis(ms.try_into().expect("a wait that is not negative"))
}

#[tokio::test(start_paused = true)]
async fn it_holds_every_job_as_the_sdks_unit_does() {
    let cases: Vec<Value> = table().into_iter().filter(is_the_stewards).collect();
    assert!(!cases.is_empty(), "the table has cases of the jobs");
    for case in cases {
        eprintln!("{}", case["case"]);
        let named = channels();
        let named: Vec<&str> = named.iter().map(String::as_str).collect();
        // Nothing is answered but what a case answers.
        let unanswered = vec![FaultAction::DropReply];
        let transport = FaultyTransport::answering(&named, unanswered, |_, _| Ok(None));
        let steward = Steward::new(Arc::new(transport.clone()), TICK, NEVER);
        let steward = Arc::new(steward.expect("a Steward"));
        let running = tokio::spawn({
            let steward = steward.clone();
            async move { steward.run().await }
        });
        let played = Played { transport, steward };
        for step in case["steps"].as_array().expect("a case's steps") {
            played.step(step).await;
        }
        assert!(!running.is_finished(), "the Steward goes on");
        running.abort();
    }
}
