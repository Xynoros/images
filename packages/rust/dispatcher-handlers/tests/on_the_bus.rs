//! What the dispatcher says on the bus, and how it answers what it hears
//! there (protocol/contract/JOBS.md): each announcement, each notice and the
//! replies to each command, over a gateway that can refuse any of them. One
//! that is refused is logged, and what comes after it is sent.
//!
//! The lines a test logs are read by running it again, alone in a process of
//! its own (`xynolog_logging::testing`).

mod support;

use serde_json::{Map, Value, json};
use std::sync::Arc;
use std::time::Duration;
use support::{Held, LARGEST_MESSAGE, frame, handled, over};
use tokio::sync::{Notify, mpsc, oneshot, watch};
use tokio::task::JoinHandle;
use xynolog::errors::{BusRequestError, TransportError, TransportErrorCode};
use xynolog::event_bus::EventBus;
use xynolog::service_texts::dispatcher_messages_refusals_list_not_sent;
use xynolog::testing::{FaultyTransport, as_id};
use xynolog::trace::active_trace;
use xynolog::transport::{
    BoxFuture, FailureListener, Failures, Frame, Frames, PendingReply, ResourceHold,
    STREAM_BACKLOG, Transport,
};
use xynolog::types::{
    ConnectionState, Envelope, FrameRefusal, FrameRefusalReason, Job, JobAnnouncement,
    JobCancelled, JobPending, ResourceId, TraceCarrier,
};
use xynolog_dispatcher_handlers::admission::wake_up;
use xynolog_dispatcher_handlers::conclusion;
use xynolog_dispatcher_handlers::handlers::{COMMANDS, Reply};
use xynolog_dispatcher_handlers::on_the_bus::{announce_each, answer_each, notify_each};
use xynolog_dispatcher_handlers::queue::{Announcement, Notice};
use xynolog_logging::testing::{logged_by, logging};

const ALICE: &str = "did:web:example.org:users:alice";
const REFUSED: &str = "the gateway took nothing";
const EVER: Duration = Duration::from_secs(60);

/// What was sent on the bus, whether the gateway took it or not.
#[derive(Debug, Clone, PartialEq)]
struct Sent {
    channel: String,
    payload: Map<String, Value>,
    correlation_id: Option<String>,
    trace: Option<TraceCarrier>,
}

impl Sent {
    /// `reply` as it is sent, in no trace.
    fn of(reply: Reply) -> Sent {
        Sent {
            channel: reply.channel.to_owned(),
            payload: reply.payload,
            correlation_id: reply.correlation_id,
            trace: None,
        }
    }
}

/// The SDK's transport with no wire, but that it takes nothing on the
/// channels it refuses, and nothing for the request it holds back until that
/// is let go. The SDK's own takes whatever is no request.
struct Gateway {
    wire: FaultyTransport,
    refuses: &'static [&'static str],
    holds_back: Option<&'static str>,
    let_go: Notify,
    sent: watch::Sender<Vec<Sent>>,
}

impl Gateway {
    fn new(refuses: &'static [&'static str], holds_back: Option<&'static str>) -> Arc<Gateway> {
        Arc::new(Gateway {
            wire: FaultyTransport::new(&COMMANDS, Vec::new()),
            refuses,
            holds_back,
            let_go: Notify::new(),
            sent: watch::channel(Vec::new()).0,
        })
    }

    /// What was sent, once that is `count` frames or more. The clock is
    /// paused, so where nothing more will be sent this fails at once.
    async fn sent(&self, count: usize) -> Vec<Sent> {
        let mut sent = self.sent.subscribe();
        tokio::time::timeout(EVER, sent.wait_for(|sent| sent.len() >= count))
            .await
            .unwrap_or_else(|_| panic!("{count} frames are sent, not {:?}", self.all_sent()))
            .expect("the gateway is there")
            .clone()
    }

    /// What was sent, by a loop that has ended.
    fn all_sent(&self) -> Vec<Sent> {
        self.sent.borrow().clone()
    }

    fn commands(&self) -> Vec<Frames> {
        COMMANDS
            .map(|command| self.frames(command).expect("the stream names it"))
            .into()
    }
}

impl Transport for Gateway {
    fn base_url(&self) -> &str {
        self.wire.base_url()
    }

    fn emit<'a>(
        &'a self,
        channel: &'a str,
        payload: Map<String, Value>,
        envelope: Envelope,
    ) -> BoxFuture<'a, Result<Option<u64>, TransportError>> {
        Box::pin(async move {
            if self.holds_back.is_some() && envelope.correlation_id.as_deref() == self.holds_back {
                self.let_go.notified().await;
            }
            self.sent.send_modify(|sent| {
                sent.push(Sent {
                    channel: channel.to_owned(),
                    payload: payload.clone(),
                    correlation_id: envelope.correlation_id.clone(),
                    trace: active_trace(),
                });
            });
            if self.refuses.contains(&channel) {
                return Err(TransportError::without_response(
                    REFUSED,
                    TransportErrorCode::Error,
                ));
            }
            self.wire.emit(channel, payload, envelope).await
        })
    }

    fn frames(&self, channel: &str) -> Result<Frames, BusRequestError> {
        self.wire.frames(channel)
    }

    fn is_subscribed(&self, channel: &str) -> bool {
        self.wire.is_subscribed(channel)
    }

    fn subscribe_to_resource(&self, resource_id: &ResourceId) -> ResourceHold {
        self.wire.subscribe_to_resource(resource_id)
    }

    fn state(&self) -> watch::Receiver<ConnectionState> {
        self.wire.state()
    }

    fn failures(&self) -> Failures {
        self.wire.failures()
    }

    fn tell_failures_to(&self, listener: FailureListener) {
        self.wire.tell_failures_to(listener);
    }

    fn track_reply(&self, correlation_id: &str, reply_channels: &[&str]) -> PendingReply {
        self.wire.track_reply(correlation_id, reply_channels)
    }

    fn bridge_into(&self, bus: Arc<EventBus>) {
        self.wire.bridge_into(bus);
    }

    fn close(&self) -> BoxFuture<'_, ()> {
        self.wire.close()
    }
}

fn pending(id: &str) -> Value {
    json!({
        "status": "pending",
        "metadata": {
            "id": id,
            "type": "mark",
            "userId": ALICE,
            "created": "2026-10-07T00:00:00.000Z",
            "revision": 1,
            "retryCount": 0,
            "maxRetries": 1,
        },
        "params": { "resourceId": "res-1", "motivation": "highlighting" },
    })
}

fn read<T: serde::de::DeserializeOwned>(value: Value) -> T {
    serde_json::from_value(value).expect("it is one")
}

/// The lines `test` logs that are warnings or errors, each as its level, its
/// message, and what it says beside them.
fn complaints(test: &str) -> Vec<(String, String, Value)> {
    logged_by(test)
        .into_iter()
        .filter_map(|mut line| {
            let mut said = |name: &str| {
                let value = line.remove(name)?;
                Some(value.as_str().expect("it is text").to_owned())
            };
            let (level, message) = (said("level")?, said("message")?);
            ["warn", "error"]
                .contains(&level.as_str())
                .then(|| (level, message, Value::Object(line)))
        })
        .collect()
}

fn complaint(level: &str, message: &str, said: Value) -> (String, String, Value) {
    (level.to_owned(), message.to_owned(), said)
}

// ── Announcements ──────────────────────────────────────────────────────────

/// That the queue let go of the job `id`.
fn let_go_of(id: &str) -> JobAnnouncement {
    JobAnnouncement::new(as_id(id))
}

/// How the job `id` stands.
fn standing(id: &str) -> JobAnnouncement {
    JobAnnouncement {
        job: Some(read::<Job>(pending(id))),
        ..let_go_of(id)
    }
}

/// Whether each of `said` was done, announced one after another through
/// `gateway`, where a message may be `largest` bytes.
async fn announced(
    gateway: &Arc<Gateway>,
    said: Vec<JobAnnouncement>,
    largest: usize,
) -> Vec<bool> {
    let (tell, announcements) = mpsc::unbounded_channel();
    let mut answers = Vec::new();
    for said in said {
        let (is_done, answer) = oneshot::channel();
        tell.send(Announcement { said, is_done })
            .expect("they are heard");
        answers.push(answer);
    }
    drop(tell);
    announce_each(gateway.clone(), announcements, largest).await;
    let mut done = Vec::new();
    for answer in answers {
        done.push(answer.await.expect("each is answered"));
    }
    done
}

#[tokio::test]
async fn each_announcement_is_sent_in_its_turn_and_is_done_when_the_gateway_took_it() {
    let gateway = Gateway::new(&[], None);
    let said = vec![standing("job-1"), standing("job-2"), let_go_of("job-1")];

    let done = announced(&gateway, said.clone(), LARGEST_MESSAGE).await;

    assert_eq!(done, [true, true, true]);
    let sent: Vec<Sent> = said
        .iter()
        .map(|said| Sent::of(Reply::announcing(said)))
        .collect();
    assert_eq!(gateway.all_sent(), sent);
    assert!(sent.iter().all(|sent| sent.channel == "job:announce"));
}

#[tokio::test]
async fn an_announcement_the_gateway_does_not_take_is_not_done() {
    logging();
    let gateway = Gateway::new(&["job:announce"], None);

    let said = vec![standing("job-1"), standing("job-2")];
    let done = announced(&gateway, said, LARGEST_MESSAGE).await;

    assert_eq!(done, [false, false]);
    assert_eq!(gateway.all_sent().len(), 2);
}

/// Saying it again would not make it smaller.
#[tokio::test]
async fn an_announcement_too_large_for_a_message_is_not_sent_and_is_done() {
    logging();
    let gateway = Gateway::new(&[], None);
    let (large, small) = (standing("job-1"), let_go_of("job-2"));

    let done = announced(&gateway, vec![large, small.clone()], BETWEEN_THEM).await;

    assert_eq!(done, [true, true]);
    assert_eq!(gateway.all_sent(), [Sent::of(Reply::announcing(&small))]);
}

/// More bytes than say that a job was let go of, and fewer than say how one stands.
const BETWEEN_THEM: usize = 300;

#[test]
fn a_job_that_was_not_announced_is_logged_with_why() {
    let unsaid = |job_id: &str, why: &str| {
        complaint(
            "warn",
            "A job was not announced",
            json!({ "component": "dispatcher", "jobId": job_id, "error": why }),
        )
    };
    assert_eq!(
        complaints("an_announcement_the_gateway_does_not_take_is_not_done"),
        [unsaid("job-1", REFUSED), unsaid("job-2", REFUSED)]
    );
    assert_eq!(
        complaints("an_announcement_too_large_for_a_message_is_not_sent_and_is_done"),
        [unsaid(
            "job-1",
            "it is larger than the 300 bytes a message may be"
        )]
    );
}

// ── Notices ────────────────────────────────────────────────────────────────

/// Workers are woken for the job `id`.
fn queued(id: &str) -> Notice {
    let job: JobPending = read(pending(id));
    Notice::Queued(wake_up(&job.metadata, &job.params).expect("a job wakes workers"))
}

/// The dispatcher concluded the job `id`.
fn concluded(id: &str) -> Notice {
    let mut job = pending(id);
    job["status"] = json!("cancelled");
    job["completedAt"] = json!("2026-10-07T00:02:00.000Z");
    Notice::Concluded(conclusion::cancelled(&read::<JobCancelled>(job)))
}

/// What is sent for `notices` through a gateway that refuses `refuses`, each
/// as its channel, its job and its correlation id.
async fn notified(
    refuses: &'static [&'static str],
    notices: Vec<Notice>,
) -> Vec<(String, Value, Option<String>)> {
    let gateway = Gateway::new(refuses, None);
    let (notify, heard) = mpsc::unbounded_channel();
    for notice in notices {
        notify.send(notice).expect("they are heard");
    }
    drop(notify);
    notify_each(gateway.clone(), heard).await;
    gateway
        .all_sent()
        .into_iter()
        .map(|sent| {
            (
                sent.channel,
                sent.payload["jobId"].clone(),
                sent.correlation_id,
            )
        })
        .collect()
}

#[tokio::test]
async fn each_notice_is_sent_in_its_turn_and_answers_nobody() {
    let notices = vec![queued("job-1"), concluded("job-2"), queued("job-3")];

    assert_eq!(
        notified(&[], notices).await,
        [
            ("job:queued".to_owned(), json!("job-1"), None),
            ("job:conclude".to_owned(), json!("job-2"), None),
            ("job:queued".to_owned(), json!("job-3"), None),
        ]
    );
}

#[tokio::test]
async fn a_notice_that_cannot_be_sent_is_sent_once_and_costs_the_next_nothing() {
    logging();
    let notices = vec![queued("job-1"), concluded("job-2"), queued("job-3")];

    let sent = notified(&["job:queued", "job:conclude"], notices).await;

    let channels: Vec<&str> = sent.iter().map(|(channel, ..)| channel.as_str()).collect();
    assert_eq!(channels, ["job:queued", "job:conclude", "job:queued"]);
}

#[test]
fn a_notice_that_was_not_sent_is_logged_with_why() {
    let not_queued = |job_id: &str| {
        complaint(
            "warn",
            "job:queued not sent",
            json!({ "component": "dispatcher", "jobId": job_id, "error": REFUSED }),
        )
    };
    assert_eq!(
        complaints("a_notice_that_cannot_be_sent_is_sent_once_and_costs_the_next_nothing"),
        [
            not_queued("job-1"),
            complaint(
                "error",
                "A reply was not sent",
                json!({
                    "component": "dispatcher",
                    "channel": "job:conclude",
                    "correlationId": null,
                    "jobId": "job-2",
                    "error": REFUSED,
                })
            ),
            not_queued("job-3"),
        ]
    );
}

// ── Commands ───────────────────────────────────────────────────────────────

fn held(ids: &[&str]) -> Held {
    Ok(ids.iter().map(|id| read::<Job>(pending(id))).collect())
}

fn asked_about(id: &str) -> Value {
    json!({ "jobId": id, "_userId": ALICE })
}

/// The commands `gateway` hears, answered over a queue holding `jobs`.
fn answering(gateway: &Arc<Gateway>, jobs: &[&str]) -> JoinHandle<()> {
    tokio::spawn(answer_each(
        gateway.clone(),
        gateway.commands(),
        Arc::new(over(held(jobs)).0),
    ))
}

/// The stream ends, and so does what answers it.
async fn ended(gateway: &Gateway, answering: JoinHandle<()>) {
    gateway.close().await;
    answering.await.expect("it ends when the stream does");
}

/// What `gateway` is sent for `frames`, answered over a queue holding `jobs`,
/// once that is `count` frames.
async fn answered(
    gateway: Arc<Gateway>,
    jobs: &[&str],
    frames: Vec<Frame>,
    count: usize,
) -> Vec<Sent> {
    let answering = answering(&gateway, jobs);
    for frame in frames {
        gateway.wire.deliver(frame);
    }
    let sent = gateway.sent(count).await;
    ended(&gateway, answering).await;
    sent
}

#[tokio::test(start_paused = true)]
async fn a_commands_replies_are_sent_in_order_with_its_correlation_id() {
    let (replies, _) = handled(
        held(&["job-1"]),
        "job:cancel-requested",
        asked_about("job-1"),
    )
    .await;
    assert_eq!(replies.len(), 2, "what it did, and that the job concluded");

    let asked = frame("job:cancel-requested", "c1", asked_about("job-1"));
    let sent = answered(Gateway::new(&[], None), &["job-1"], vec![asked], 2).await;

    assert_eq!(sent, replies.into_iter().map(Sent::of).collect::<Vec<_>>());
    assert_eq!(sent[0].correlation_id.as_deref(), Some("c1"));
}

#[tokio::test(start_paused = true)]
async fn a_reply_that_cannot_be_sent_is_sent_once_and_the_next_command_is_answered() {
    logging();
    let gateway = Gateway::new(&["job:status-failed"], None);
    let asked = ["c1", "c2"].map(|id| frame("job:status-requested", id, asked_about("job-9")));

    let sent = answered(gateway, &[], asked.into(), 2).await;

    let sent: Vec<_> = sent
        .iter()
        .map(|sent| (sent.channel.as_str(), sent.correlation_id.as_deref()))
        .collect();
    assert_eq!(
        sent,
        [
            ("job:status-failed", Some("c1")),
            ("job:status-failed", Some("c2")),
        ]
    );
}

/// A client that asked for a page is told that it gets none, where the page
/// could not be sent (JOBS.md § `job:list-requested`).
#[tokio::test(start_paused = true)]
async fn a_page_of_jobs_that_cannot_be_sent_is_answered_with_the_failure() {
    let gateway = Gateway::new(&["job:list-result"], None);

    let sent = answered(gateway, &["job-1"], vec![a_page_asked_for()], 2).await;

    assert_eq!(sent[0].channel, "job:list-result");
    let Value::Object(failure) =
        json!({ "message": dispatcher_messages_refusals_list_not_sent(REFUSED) })
    else {
        unreachable!("an object");
    };
    assert_eq!(
        sent[1..],
        [Sent {
            channel: "job:list-failed".to_owned(),
            payload: failure,
            correlation_id: Some("c1".to_owned()),
            trace: None,
        }]
    );
}

fn a_page_asked_for() -> Frame {
    frame(
        "job:list-requested",
        "c1",
        json!({ "limit": 200, "_userId": ALICE, "_roles": ["xynolog-user"] }),
    )
}

#[tokio::test(start_paused = true)]
async fn nothing_is_sent_for_a_failure_that_cannot_be_sent_either() {
    logging();
    let gateway = Gateway::new(&["job:list-result", "job:list-failed"], None);
    let next = frame("job:status-requested", "c2", asked_about("job-1"));

    // The page is answered for, and refused twice, before the next is asked.
    let answering = answering(&gateway, &["job-1"]);
    gateway.wire.deliver(a_page_asked_for());
    gateway.sent(2).await;
    gateway.wire.deliver(next);
    let sent = gateway.sent(3).await;
    ended(&gateway, answering).await;

    let channels: Vec<&str> = sent.iter().map(|sent| sent.channel.as_str()).collect();
    assert_eq!(
        channels,
        ["job:list-result", "job:list-failed", "job:status-result"]
    );
}

#[test]
fn a_reply_that_was_not_sent_is_logged_with_why() {
    let unsent = |channel: &str, correlation_id: &str, job_id: Value| {
        complaint(
            "error",
            "A reply was not sent",
            json!({
                "component": "dispatcher",
                "channel": channel,
                "correlationId": correlation_id,
                "jobId": job_id,
                "error": REFUSED,
            }),
        )
    };
    assert_eq!(
        complaints("a_reply_that_cannot_be_sent_is_sent_once_and_the_next_command_is_answered"),
        ["c1", "c2"].map(|asked| unsent("job:status-failed", asked, json!("job-9")))
    );
    assert_eq!(
        complaints("nothing_is_sent_for_a_failure_that_cannot_be_sent_either"),
        ["job:list-result", "job:list-failed"].map(|channel| unsent(channel, "c1", Value::Null))
    );
}

#[tokio::test(start_paused = true)]
async fn a_command_does_not_wait_for_the_replies_to_the_one_before() {
    let gateway = Gateway::new(&[], Some("c1"));
    let answering = answering(&gateway, &["job-1"]);

    for asked in ["c1", "c2"] {
        gateway
            .wire
            .deliver(frame("job:status-requested", asked, asked_about("job-1")));
    }
    let first = gateway.sent(1).await;
    gateway.let_go.notify_one();
    let both = gateway.sent(2).await;
    ended(&gateway, answering).await;

    let whose = |sent: &[Sent]| -> Vec<Option<String>> {
        sent.iter()
            .map(|sent| sent.correlation_id.clone())
            .collect()
    };
    assert_eq!(whose(&first), [Some("c2".to_owned())]);
    assert_eq!(whose(&both), [Some("c2".to_owned()), Some("c1".to_owned())]);
}

#[tokio::test(start_paused = true)]
async fn a_reply_is_sent_in_the_trace_its_command_arrived_in() {
    let trace = TraceCarrier {
        traceparent: "00-0af7651916cd43dd8448eb211c80319c-b7ad6b7169203331-01".to_owned(),
        tracestate: None,
    };
    let asked = Frame {
        trace: Some(trace.clone()),
        ..frame("job:status-requested", "c1", asked_about("job-1"))
    };

    let sent = answered(Gateway::new(&[], None), &["job-1"], vec![asked], 1).await;

    assert_eq!(sent[0].trace, Some(trace));
}

#[tokio::test(start_paused = true)]
async fn a_frame_that_is_refused_costs_the_next_command_nothing() {
    logging();
    let gateway = Gateway::new(&[], None);
    let answering = answering(&gateway, &["job-1"]);

    gateway.wire.deliver_refusal(FrameRefusal {
        channel: "job:status-requested".to_owned(),
        member: "payload".to_owned(),
        reason: FrameRefusalReason::Lacks,
        payload: None,
        scope: None,
        correlation_id: None,
    });
    gateway
        .wire
        .deliver(frame("job:status-requested", "c1", asked_about("job-1")));
    let sent = gateway.sent(1).await;
    ended(&gateway, answering).await;

    assert_eq!(sent[0].channel, "job:status-result");
}

/// How many more commands come than a reader may fall behind by.
const TOO_MANY: usize = 3;

#[tokio::test(start_paused = true)]
async fn commands_that_were_missed_are_counted_and_the_rest_answered() {
    logging();
    // Nothing is read until all of them have come.
    let asked =
        vec![frame("job:status-requested", "c1", asked_about("job-1")); STREAM_BACKLOG + TOO_MANY];

    let sent = answered(Gateway::new(&[], None), &["job-1"], asked, STREAM_BACKLOG).await;

    assert_eq!(sent.len(), STREAM_BACKLOG);
}

#[test]
fn a_frame_that_was_not_read_is_logged() {
    assert_eq!(
        complaints("a_frame_that_is_refused_costs_the_next_command_nothing"),
        [complaint(
            "error",
            "A frame refused",
            json!({
                "component": "dispatcher",
                "channel": "job:status-requested",
                "member": "payload",
                "reason": "lacks",
            })
        )]
    );
    assert_eq!(
        complaints("commands_that_were_missed_are_counted_and_the_rest_answered"),
        [complaint(
            "error",
            "Frames missed",
            json!({ "component": "dispatcher", "missed": TOO_MANY })
        )]
    );
}
