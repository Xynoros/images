//! What the tests of a job, and of the worker that claims it, share: a real
//! client over the SDK's doubles, and jobs handed over by real claims.
//!
//! The test plays the dispatcher and the record by what it gives the rig,
//! and the gateway by what it seeds: a resource's bytes, and the text of a
//! PDF. The record says of a resource what the gateway holds of it, unless
//! the test has it say otherwise. The test reads back everything that was
//! sent. The transport's
//! stream names the channels the rig is made with and no others, so a request
//! whose reply they could not carry is refused where it is made.
//!
//! The gateway takes a millisecond over each reply, which is what lets a
//! cancellation arrive, and be read, while one is awaited.
//!
//! Behind the `testing` feature, which tests turn on and no binary does.

pub mod recorded;

use std::collections::{BTreeMap, VecDeque};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use futures::FutureExt;
use serde_json::{Map, Value, json};
use tokio::sync::watch;
use xynolog::bus::reply_channels_for;
use xynolog::claims::{Claims, HeldJob, JOB_CLAIM_CHANNELS, JOB_COMMIT_CHANNELS};
use xynolog::client::{ClientOptions, ClientTiming, XynologClient};
use xynolog::errors::{BusRequestError, TransportError};
use xynolog::event_bus::EventBus;
use xynolog::job_filter::job_matches_filter;
use xynolog::prelude::JobNamespace;
use xynolog::service_texts::archivist_messages_refusals_annotation_not_found;
use xynolog::testing::{ContentCall, FaultAction, FaultyTransport, InMemoryContent, as_id};
use xynolog::transport::{
    BoxFuture, ContentTransport, FailureListener, Failures, Frame, Frames, PendingReply,
    ResourceHold, Transport, Upload,
};
use xynolog::types::{
    AddRepresentationResponse, Annotation, Binary, BrowseAnnotationRequest, BusFrame, ClaimOptions,
    ConnectionState, Conversation, ConversationId, ConversationRunDetail, CreateResourceResponse,
    Envelope, ExtractionOutcome, GetAnnotationResponse, GetAnnotationsResponse,
    GetResourceResponse, InferenceLimits, Instrument, JobClaimCommand, KbDid,
    PutAnchoredTextRequest, PutBinaryRequest, PutGivenTextRequest, PutMessageRequest,
    PutRepresentationRequest, ResourceId, ResourceRepresentation, ResourceRepresentationStream,
    RunId, TurnId, byte_source_of,
};
use xynolog_inference::client::Limits;
use xynolog_pdf_text::packed::packed;

/// The resource the jobs here are about.
pub const SOURCE: &str = "res-source";

/// The bytes of a PDF here, which nothing opens.
pub const PDF: &[u8] = b"%PDF-1.7 a document";

/// The job a test that has one hands over.
pub const JOB: &str = "job-1";

/// How long the gateway takes over a reply, and a model over an answer.
pub const A_MOMENT: Duration = Duration::from_millis(1);

/// What a job that a test has done is said to be done with.
pub fn instrument() -> Vec<Instrument> {
    vec![Instrument {
        provider: Some("test".to_owned()),
        ..Instrument::new("test")
    }]
}

/// A model's one window, for its prompt and its answer.
pub fn window(tokens: u64) -> Limits {
    Limits {
        wire: InferenceLimits {
            accepts_temperature: None,
            ..InferenceLimits::new(tokens, tokens)
        },
        output_tokens_per_hour: None,
    }
}

// ── the gateway, the dispatcher and the record ──────────────────────────

/// A job the dispatcher has, to hand to the next claim that accepts it, or to
/// the next of all, `whatever` it accepts.
struct Queued {
    job: Value,
    whatever: bool,
}

impl Queued {
    fn is_for(&self, claim: &JobClaimCommand) -> bool {
        let described = json!({
            "jobType": self.job["metadata"]["type"],
            "params": self.job["params"],
        });
        self.whatever
            || claim
                .accepts
                .iter()
                .any(|filter| job_matches_filter(filter, &described))
    }
}

#[derive(Default)]
struct Parties {
    queue: Mutex<VecDeque<Queued>>,
    /// What every claim is refused with, where it is.
    claims_refused: Mutex<Option<Value>>,
    /// The representations the record says each resource has, where those are
    /// not what the gateway holds of it.
    described: Mutex<BTreeMap<String, Value>>,
    /// The representations the record says a resource has the next times it is
    /// asked about one: none, for what it says otherwise.
    described_next: Mutex<VecDeque<Option<Value>>>,
    /// The annotations the record holds, by the resource and by their id.
    annotations: Mutex<BTreeMap<(String, String), Annotation>>,
    /// Every batch the record took: the resource, and its annotations.
    commits: Mutex<Vec<(String, Vec<Value>)>>,
    /// What the record refuses the next batches with: none, for one it takes.
    commit_refusals: Mutex<VecDeque<Option<Value>>>,
    /// Whether a cancellation arrives as each batch is with the record.
    cancelling: Mutex<bool>,
}

impl Parties {
    /// The place in the queue of the job the claim `asked` is handed.
    fn for_claim(&self, asked: &Map<String, Value>) -> Option<usize> {
        let claim: JobClaimCommand =
            serde_json::from_value(Value::Object(asked.clone())).expect("a claim");
        let queue = self.queue.lock().expect("the queue");
        queue.iter().position(|queued| queued.is_for(&claim))
    }

    fn handed(&self, asked: &Map<String, Value>) -> Option<Value> {
        let at = self.for_claim(asked)?;
        let queued = self.queue.lock().expect("the queue").remove(at);
        queued.map(|queued| queued.job)
    }

    /// What the record says of the resource `asked` about, whose files are in
    /// `content`; or none, where it has no such resource.
    fn resource(&self, asked: &Map<String, Value>, content: &InMemoryContent) -> Option<Value> {
        let id = asked["resourceId"].as_str().expect("a resource");
        let next = self.described_next.lock().expect("the next descriptions");
        let stated = self.described.lock().expect("the descriptions");
        let representations = match next.front() {
            Some(Some(next)) => next.clone(),
            Some(None) | None => match stated.get(id) {
                Some(stated) => stated.clone(),
                None => {
                    let held = content.representations(&as_id(id));
                    (!held.is_empty()).then(|| json!(held))?
                }
            },
        };
        Some(json!({
            "@context": "https://schema.org",
            "@id": id,
            "name": "A resource",
            "representations": representations,
        }))
    }

    /// The annotation `asked` for, where the record holds it.
    fn annotation(&self, asked: &Map<String, Value>) -> Option<Annotation> {
        let asked: BrowseAnnotationRequest =
            serde_json::from_value(Value::Object(asked.clone())).expect("a read of an annotation");
        let of = (asked.resource_id.into(), asked.annotation_id.into());
        let held = self.annotations.lock().expect("the annotations");
        held.get(&of).cloned()
    }
}

/// What a test has happen as a text is sent, to what the gateway holds.
type Meanwhile = Box<dyn FnOnce(&InMemoryContent) + Send>;

/// What the gateway does with what is read of a resource, and with the texts
/// it is sent, where that is not what the SDK's double of it does.
#[derive(Default)]
struct Scripted {
    /// What it refuses the next reads of a resource's bytes with.
    reads_refused: VecDeque<TransportError>,
    /// The pieces the next display that is read as a stream arrives in.
    streamed: Option<Vec<bytes::Bytes>>,
    /// What it refuses the next texts with.
    texts_refused: VecDeque<TransportError>,
    meanwhile: Option<Meanwhile>,
}

/// What the gateway holds of resources: the SDK's double of it, except for
/// what a test scripts.
struct Content {
    held: InMemoryContent,
    scripted: Arc<Mutex<Scripted>>,
}

impl Content {
    fn scripted(&self) -> MutexGuard<'_, Scripted> {
        self.scripted.lock().expect("the script")
    }
}

impl ContentTransport for Content {
    fn put_binary(&self, request: PutBinaryRequest) -> Upload<CreateResourceResponse> {
        self.held.put_binary(request)
    }

    fn put_representation(
        &self,
        resource_id: &ResourceId,
        request: PutRepresentationRequest,
    ) -> Upload<AddRepresentationResponse> {
        self.held.put_representation(resource_id, request)
    }

    fn put_anchored_text(
        &self,
        resource_id: &ResourceId,
        request: PutAnchoredTextRequest,
    ) -> Upload<AddRepresentationResponse> {
        let meanwhile = self.scripted().meanwhile.take();
        if let Some(meanwhile) = meanwhile {
            meanwhile(&self.held);
        }
        match self.scripted().texts_refused.pop_front() {
            None => self.held.put_anchored_text(resource_id, request),
            Some(refusal) => Upload::new(
                tokio::sync::mpsc::unbounded_channel().1,
                Box::pin(async { Err(refusal) }),
            ),
        }
    }

    fn put_message(
        &self,
        conversation_id: &ConversationId,
        turn_id: &TurnId,
        request: PutMessageRequest,
    ) -> Upload<CreateResourceResponse> {
        self.held.put_message(conversation_id, turn_id, request)
    }

    fn put_given_text(&self, request: PutGivenTextRequest) -> Upload<CreateResourceResponse> {
        self.held.put_given_text(request)
    }

    fn get_binary<'a>(
        &'a self,
        resource_id: &'a ResourceId,
        checksum: Option<&'a str>,
    ) -> BoxFuture<'a, Result<ResourceRepresentation, TransportError>> {
        Box::pin(async move {
            // The double keeps the read, whatever comes of it.
            let read = self.held.get_binary(resource_id, checksum).await;
            match self.scripted().reads_refused.pop_front() {
                None => read,
                Some(refusal) => Err(refusal),
            }
        })
    }

    fn get_binary_stream<'a>(
        &'a self,
        resource_id: &'a ResourceId,
        checksum: Option<&'a str>,
    ) -> BoxFuture<'a, Result<ResourceRepresentationStream, TransportError>> {
        Box::pin(async move {
            let read = self.held.get_binary_stream(resource_id, checksum).await?;
            let refused = self.scripted().reads_refused.pop_front();
            if let Some(refusal) = refused {
                return Err(refusal);
            }
            Ok(match self.scripted().streamed.take() {
                None => read,
                Some(pieces) => ResourceRepresentationStream {
                    stream: Box::pin(futures::stream::iter(pieces.into_iter().map(Ok))),
                    ..read
                },
            })
        })
    }

    fn get_resource_graph<'a>(
        &'a self,
        resource_id: &'a ResourceId,
    ) -> BoxFuture<'a, Result<GetResourceResponse, TransportError>> {
        self.held.get_resource_graph(resource_id)
    }

    fn get_annotations<'a>(
        &'a self,
        resource_id: &'a ResourceId,
    ) -> BoxFuture<'a, Result<GetAnnotationsResponse, TransportError>> {
        self.held.get_annotations(resource_id)
    }

    fn get_conversation<'a>(
        &'a self,
        conversation_id: &'a ConversationId,
    ) -> BoxFuture<'a, Result<Conversation, TransportError>> {
        self.held.get_conversation(conversation_id)
    }

    fn get_conversation_run<'a>(
        &'a self,
        conversation_id: &'a ConversationId,
        run_id: &'a RunId,
    ) -> BoxFuture<'a, Result<ConversationRunDetail, TransportError>> {
        self.held.get_conversation_run(conversation_id, run_id)
    }
}

/// What the gateway does with the messages of one channel.
#[derive(Clone)]
enum Taking {
    /// It takes none until told to.
    Held(watch::Receiver<bool>),
    /// It refuses each, with this.
    Refused(TransportError),
}

/// The gateway: the SDK's double of it, except that the messages of a
/// channel may be held before they are taken, or refused. The double takes
/// whatever is sent on a channel that asks for no reply.
struct Gateway {
    double: FaultyTransport,
    taking: Arc<Mutex<BTreeMap<String, Taking>>>,
}

impl Transport for Gateway {
    fn base_url(&self) -> &str {
        self.double.base_url()
    }

    fn emit<'a>(
        &'a self,
        channel: &'a str,
        payload: Map<String, Value>,
        envelope: Envelope,
    ) -> BoxFuture<'a, Result<Option<u64>, TransportError>> {
        Box::pin(async move {
            let taking = self.taking.lock().expect("the gate").get(channel).cloned();
            match taking {
                Some(Taking::Refused(refusal)) => return Err(refusal),
                Some(Taking::Held(mut until)) => {
                    until.wait_for(|taken| *taken).await.expect("it is let go");
                }
                None => {}
            }
            self.double.emit(channel, payload, envelope).await
        })
    }

    fn frames(&self, channel: &str) -> Result<Frames, BusRequestError> {
        self.double.frames(channel)
    }

    fn is_subscribed(&self, channel: &str) -> bool {
        self.double.is_subscribed(channel)
    }

    fn subscribe_to_resource(&self, resource_id: &ResourceId) -> ResourceHold {
        self.double.subscribe_to_resource(resource_id)
    }

    fn state(&self) -> watch::Receiver<ConnectionState> {
        self.double.state()
    }

    fn failures(&self) -> Failures {
        self.double.failures()
    }

    fn tell_failures_to(&self, listener: FailureListener) {
        self.double.tell_failures_to(listener);
    }

    fn track_reply(&self, correlation_id: &str, reply_channels: &[&str]) -> PendingReply {
        self.double.track_reply(correlation_id, reply_channels)
    }

    fn bridge_into(&self, bus: Arc<EventBus>) {
        self.double.bridge_into(bus);
    }

    fn close(&self) -> BoxFuture<'_, ()> {
        self.double.close()
    }
}

/// A text a job sent: whose it is, what was said of it, and its file.
pub struct Sent {
    pub resource_id: ResourceId,
    pub request: PutAnchoredTextRequest,
    pub file: Value,
}

/// A knowledge base jobs are done for, and all that was sent it.
pub struct Rig {
    pub kb: KbDid,
    /// Shared, as it is among the tasks of a worker.
    pub client: Arc<XynologClient>,
    pub transport: FaultyTransport,
    pub content: InMemoryContent,
    scripted: Arc<Mutex<Scripted>>,
    taking: Arc<Mutex<BTreeMap<String, Taking>>>,
    parties: Arc<Parties>,
}

/// A frame of `payload` on `channel`, the request `correlation_id` names
/// where it is one.
fn frame(channel: &str, payload: Value, correlation_id: Option<&str>) -> Frame {
    let Value::Object(payload) = payload else {
        panic!("a payload is an object")
    };
    Frame {
        bus_frame: BusFrame {
            channel: channel.to_owned(),
            payload,
            correlation_id: correlation_id.map(str::to_owned),
            scope: None,
        },
        trace: None,
        stream_id: None,
    }
}

/// The frame that tells a worker its job is cancelled.
fn cancellation() -> Frame {
    frame("job:cancel-requested", json!({ "jobId": JOB }), None)
}

/// A job `id` of `job_type`, as a claim hands it over, that states `params`,
/// and of which the record says `metadata`.
pub fn job(id: &str, job_type: &str, params: Value, metadata: Value) -> Value {
    let mut job = json!({
        "status": "running",
        "metadata": {
            "id": id,
            "type": job_type,
            "userId": "did:web:test.local:users:requester",
            "created": "2026-01-01T00:00:00.000Z",
            "retryCount": 0,
            "revision": 1,
            "maxRetries": 1,
        },
        "params": { "resourceId": SOURCE },
        "startedAt": "2026-01-01T00:00:01.000Z",
        "progress": {},
    });
    for (part, more) in [("metadata", metadata), ("params", params)] {
        let Value::Object(more) = more else {
            panic!("{part} is an object")
        };
        job[part].as_object_mut().expect("an object").extend(more);
    }
    job
}

/// `content` holds `bytes` as the display of `resource_id`, and nothing else
/// of it.
pub fn hold_file(
    content: &InMemoryContent,
    resource_id: &ResourceId,
    media_type: &str,
    bytes: &[u8],
) {
    let bytes = bytes::Bytes::copy_from_slice(bytes);
    content.seed(
        resource_id,
        ResourceRepresentation {
            data: Binary(bytes),
            content_type: media_type.to_owned(),
        },
    );
}

/// Somebody gives `resource_id`, whose display is in `content`, the text
/// `outcome`, in place of the one `replaces` names. Answers its checksum.
pub fn given_by_another(
    content: &InMemoryContent,
    resource_id: &ResourceId,
    outcome: &ExtractionOutcome,
    replaces: Option<String>,
) -> String {
    let [display, ..] = &content.representations(resource_id)[..] else {
        panic!("{resource_id} is held")
    };
    let read_from = display.checksum.clone().expect("a display's checksum");
    let file = serde_json::to_vec(&packed(outcome)).expect("a text is written");
    let request = PutAnchoredTextRequest {
        replaces,
        ..PutAnchoredTextRequest::new(byte_source_of(file), read_from)
    };
    let adding = content
        .put_anchored_text(resource_id, request)
        .into_future();
    let added = adding.now_or_never().expect("nothing is waited for");
    let text = added.expect("the text is taken").representation;
    text.checksum.expect("a text's checksum")
}

impl Rig {
    /// One whose stream names what a job awaits.
    pub fn for_a_job() -> Rig {
        let awaited: Vec<&str> = JOB_CLAIM_CHANNELS
            .into_iter()
            .chain(JOB_COMMIT_CHANNELS)
            .chain(reply_channels_for(&[
                "browse:resource-requested",
                "browse:annotation-requested",
            ]))
            .collect();
        Rig::naming(&awaited)
    }

    /// One whose stream names `channels`.
    pub fn naming(channels: &[&str]) -> Rig {
        let parties = Arc::new(Parties::default());
        let content = InMemoryContent::default();
        let (playing, held) = (parties.clone(), content.clone());
        let transport = FaultyTransport::answering(
            channels,
            vec![FaultAction::Delay(A_MOMENT)],
            move |operation, payload| {
                let resource_id = payload.get("resourceId").and_then(Value::as_str);
                match (operation, resource_id) {
                    ("job:claim", _) => Ok(playing.handed(payload)),
                    ("browse:resource-requested", _) => {
                        let resource = playing.resource(payload, &held).expect("it is held");
                        let mut next = playing.described_next.lock().expect("the next ones");
                        next.pop_front();
                        Ok(Some(json!({ "resource": resource, "lastSequence": 1 })))
                    }
                    ("browse:annotation-requested", _) => {
                        let held = GetAnnotationResponse {
                            annotation: playing.annotation(payload).expect("it is held"),
                            resource: None,
                            resolved_resource: None,
                        };
                        Ok(Some(serde_json::to_value(held).expect("an answer")))
                    }
                    ("mark:commit", Some(id)) => {
                        let batch = payload["annotations"].as_array().expect("a batch").clone();
                        let ids: Vec<Value> = batch
                            .iter()
                            .map(|annotation| annotation["id"].clone())
                            .collect();
                        playing
                            .commits
                            .lock()
                            .expect("the record")
                            .push((id.to_owned(), batch));
                        Ok(Some(
                            json!({ "persisted": ids.len(), "annotationIds": ids }),
                        ))
                    }
                    _ => Err(format!("nothing is scripted to answer {operation}")),
                }
            },
        );
        let (playing, held) = (parties.clone(), content.clone());
        let wire = transport.clone();
        transport.refuse_when(move |operation, payload| match operation {
            "job:claim" => {
                let refused = playing.claims_refused.lock().expect("the refusal").clone();
                let pending = playing.for_claim(payload).is_some();
                refused.or_else(|| {
                    (!pending).then(
                        || json!({ "code": "none-pending", "message": "No pending job matches" }),
                    )
                })
            }
            "browse:resource-requested" => playing.resource(payload, &held).is_none().then(|| {
                let id = payload["resourceId"].as_str().expect("a resource");
                json!({ "code": "not-found", "message": format!("Resource not found: {id}") })
            }),
            "browse:annotation-requested" => playing.annotation(payload).is_none().then(|| {
                json!({
                    "code": "not-found",
                    "message": archivist_messages_refusals_annotation_not_found(),
                })
            }),
            "mark:commit" => {
                if *playing.cancelling.lock().expect("the switch") {
                    wire.deliver(cancellation());
                }
                playing
                    .commit_refusals
                    .lock()
                    .expect("the refusals")
                    .pop_front()
                    .flatten()
            }
            _ => None,
        });
        let scripted = Arc::default();
        let taking = Arc::default();
        let client = Arc::new(XynologClient::new(
            Arc::new(Gateway {
                double: transport.clone(),
                taking: Arc::clone(&taking),
            }),
            Arc::new(Content {
                held: content.clone(),
                scripted: Arc::clone(&scripted),
            }),
            None,
            ClientOptions {
                timing: ClientTiming::default(),
                cache_persistence: None,
            },
        ));
        Rig {
            kb: KbDid::new("did:web:test.local").expect("a knowledge base's DID"),
            client,
            transport,
            content,
            scripted,
            taking,
            parties,
        }
    }

    /// One with a resource of `text`.
    pub fn of(text: &str) -> Rig {
        let rig = Rig::for_a_job();
        rig.text("text/markdown", text);
        rig
    }

    /// One with a PDF, whose text nobody has made. What its bytes are is
    /// nobody's here to say.
    pub fn of_pdf() -> Rig {
        let rig = Rig::for_a_job();
        rig.hold_file(&source(), "application/pdf", PDF);
        rig
    }

    /// The same, whose display has the text `outcome`, or none for the reason
    /// it gives.
    pub fn with_text(self, outcome: Value) -> Rig {
        let outcome = serde_json::from_value(outcome).expect("an outcome");
        self.give_text(&source(), &outcome, None);
        self
    }

    /// Somebody gives `resource_id`, whose display the gateway holds, the text
    /// `outcome`, in place of the one `replaces` names. Answers its checksum.
    pub fn give_text(
        &self,
        resource_id: &ResourceId,
        outcome: &ExtractionOutcome,
        replaces: Option<String>,
    ) -> String {
        given_by_another(&self.content, resource_id, outcome, replaces)
    }

    /// Give the gateway the resource, of `text`.
    pub fn text(&self, media_type: &str, text: &str) {
        self.hold_file(&source(), media_type, text.as_bytes());
    }

    /// The gateway holds `bytes` as the display of `resource_id`, and nothing
    /// else of it.
    pub fn hold_file(&self, resource_id: &ResourceId, media_type: &str, bytes: &[u8]) {
        hold_file(&self.content, resource_id, media_type, bytes);
    }

    /// The record says that the resource has these `representations`, whatever
    /// the gateway holds.
    pub fn describe(&self, representations: &[Value]) {
        let mut described = self.parties.described.lock().expect("the descriptions");
        described.insert(SOURCE.to_owned(), json!(representations));
    }

    /// The record says that of whichever resource it is asked about once the
    /// next `asks` are answered, and of none after it.
    pub fn describe_after(&self, asks: usize, representations: &[Value]) {
        let next = &self.parties.described_next;
        let mut next = next.lock().expect("the next descriptions");
        next.extend((0..asks).map(|_| None));
        next.push_back(Some(json!(representations)));
    }

    /// The gateway refuses the next read of a resource's bytes.
    pub fn refuse_a_read(&self, refusal: TransportError) {
        self.scripted().reads_refused.push_back(refusal);
    }

    /// The gateway refuses the next text it is sent.
    pub fn refuse_a_text(&self, refusal: TransportError) {
        self.scripted().texts_refused.push_back(refusal);
    }

    /// The next display that is read as a stream arrives as `pieces`, whatever
    /// the gateway holds.
    pub fn stream(&self, pieces: Vec<bytes::Bytes>) {
        self.scripted().streamed = Some(pieces);
    }

    /// `happening` happens to what the gateway holds as the next text arrives
    /// there.
    pub fn as_a_text_is_sent(&self, happening: impl FnOnce(&InMemoryContent) + Send + 'static) {
        self.scripted().meanwhile = Some(Box::new(happening));
    }

    fn scripted(&self) -> MutexGuard<'_, Scripted> {
        self.scripted.lock().expect("the script")
    }

    /// Give the record the annotation `id` of the resource `resource_id`,
    /// whose target is `target`.
    pub fn annotate(&self, resource_id: &str, id: &str, target: Value) {
        let annotation = serde_json::from_value(json!({
            "@context": "http://www.w3.org/ns/anno.jsonld", "type": "Annotation", "id": id,
            "motivation": "highlighting", "target": target,
            "created": "2026-01-01T00:00:00.000Z",
        }))
        .expect("an annotation");
        let mut held = self.parties.annotations.lock().expect("the annotations");
        held.insert((resource_id.to_owned(), id.to_owned()), annotation);
    }

    /// The record takes the next `taken` batches, refuses the one after, and
    /// takes those that follow.
    pub fn refuse_a_commit_after(&self, taken: usize, message: &str) {
        let mut refusals = self.parties.commit_refusals.lock().expect("the refusals");
        refusals.extend((0..taken).map(|_| None));
        refusals.push_back(Some(json!({ "message": message })));
    }

    /// The record refuses the next batch, and takes those after it.
    pub fn refuse_a_commit(&self, message: &str) {
        self.refuse_a_commit_after(0, message);
    }

    /// The gateway takes nothing sent on `channel` until what this answers is
    /// told that it does.
    pub fn hold(&self, channel: &str) -> watch::Sender<bool> {
        let (take, taken) = watch::channel(false);
        self.take(channel, Taking::Held(taken));
        take
    }

    /// The gateway takes nothing sent on `channel`, and answers `refusal`.
    pub fn refuse(&self, channel: &str, refusal: TransportError) {
        self.take(channel, Taking::Refused(refusal));
    }

    fn take(&self, channel: &str, taking: Taking) {
        let mut every = self.taking.lock().expect("the gate");
        every.insert(channel.to_owned(), taking);
    }

    /// A cancellation arrives while each batch from now on is with the record.
    pub fn cancel_as_it_commits(&self) {
        *self.parties.cancelling.lock().expect("the switch") = true;
    }

    /// What has a cancellation of the job arrive.
    pub fn canceller(&self) -> impl Fn() + Send + Sync + 'static {
        let transport = self.transport.clone();
        move || transport.deliver(cancellation())
    }

    /// The dispatcher has `job`, for the next claim that accepts it.
    pub fn queue(&self, job: Value) {
        self.queued(job, false);
    }

    /// The dispatcher hands `job` to the next claim, whatever it accepts.
    pub fn queue_for_whoever_claims(&self, job: Value) {
        self.queued(job, true);
    }

    fn queued(&self, job: Value, whatever: bool) {
        let mut queue = self.parties.queue.lock().expect("the queue");
        queue.push_back(Queued { job, whatever });
    }

    /// The dispatcher announces `job` to every worker.
    pub fn announce(&self, job: &Value) {
        let announced = json!({
            "jobId": job["metadata"]["id"],
            "jobType": job["metadata"]["type"],
            "resourceId": job["params"]["resourceId"],
            "userId": job["metadata"]["userId"],
            "params": job["params"],
        });
        self.deliver("job:queued", announced, None);
    }

    /// Every claim from now on is refused with `refusal`, or none is.
    pub fn refuse_claims(&self, refusal: Option<Value>) {
        *self.parties.claims_refused.lock().expect("the refusal") = refusal;
    }

    /// `payload` arrives on `channel`, as the request `correlation_id` names
    /// where it is one.
    pub fn deliver(&self, channel: &str, payload: Value, correlation_id: Option<&str>) {
        self.transport
            .deliver(frame(channel, payload, correlation_id));
    }

    /// The job of `job_type` that states `params`, and of which the record
    /// says `metadata`, handed over by a real claim, and the claiming it is
    /// held by.
    pub async fn handed_over(
        &self,
        job_type: &str,
        params: Value,
        metadata: Value,
    ) -> (Claims, HeldJob) {
        self.queue(job(JOB, job_type, params, metadata));
        let everything = serde_json::from_value(json!([
            { "jobType": "yield", "params": { "yields": "resource" } },
            {
                "jobType": "yield",
                "params": { "yields": "anchored-text", "mediaType": "application/pdf" },
            },
            { "jobType": "mark", "params": { "motivation": "highlighting" } },
            { "jobType": "mark", "params": { "motivation": "commenting" } },
            { "jobType": "mark", "params": { "motivation": "assessing" } },
            { "jobType": "mark", "params": { "motivation": "linking" } },
            { "jobType": "mark", "params": { "motivation": "tagging" } },
        ]))
        .expect("the filters of every job");
        let claims = self.client.job.claim(ClaimOptions::new(everything));
        match claims.next().await {
            Some(Ok(held)) => (claims, held),
            Some(Err(refusal)) => panic!("the claim was refused: {refusal:?}"),
            None => panic!("the claiming ended"),
        }
    }

    /// A cancellation of the job arrives, and is read.
    pub async fn cancelled(&self, mut told: watch::Receiver<bool>) {
        self.transport.deliver(cancellation());
        told.wait_for(|cancelled| *cancelled)
            .await
            .expect("the cancellation is told");
    }

    /// What the job sent on `channel`, in order.
    pub fn sent(&self, channel: &str) -> Vec<Value> {
        self.transport
            .emitted()
            .into_iter()
            .filter(|frame| frame.bus_frame.channel == channel)
            .map(|frame| Value::Object(frame.bus_frame.payload))
            .collect()
    }

    /// What each message the job sent on `channel` says it was done with, in
    /// order: null of one that does not say.
    pub fn instruments(&self, channel: &str) -> Vec<Value> {
        self.sent(channel)
            .iter()
            .map(|said| said["instrument"].clone())
            .collect()
    }

    /// Each report the job made.
    pub fn reports(&self) -> Vec<Value> {
        self.sent("job:report-progress")
            .into_iter()
            .map(|said| said["progress"].clone())
            .collect()
    }

    /// The code of each report's message.
    pub fn codes(&self) -> Vec<String> {
        self.reports()
            .iter()
            .map(|said| said["message"]["code"].as_str().expect("a code").to_owned())
            .collect()
    }

    /// Each text the job sent, and the file it sent it as. One that a test
    /// gave a resource names no job.
    pub fn texts(&self) -> Vec<Sent> {
        let calls = self.content.calls().into_iter();
        let texts = calls.filter_map(|call| match call {
            ContentCall::PutAnchoredText {
                resource_id,
                request,
                bytes,
            } => Some(Sent {
                resource_id,
                request: *request,
                file: serde_json::from_slice(&bytes).expect("a text is JSON"),
            }),
            _ => None,
        });
        texts.filter(|sent| sent.request.job_id.is_some()).collect()
    }

    /// Each batch the record took, with the resource it was committed on.
    pub fn commits(&self) -> Vec<(String, Vec<Value>)> {
        self.parties.commits.lock().expect("the record").clone()
    }
}

/// A job's work is done in a task of its own, which any thread may carry on.
pub fn sent_between_threads<Work: Future + Send>(work: Work) -> Work {
    work
}

pub fn source() -> ResourceId {
    as_id(SOURCE)
}

// ── what is expected, as the wire carries it ────────────────────────────

/// A report: its percentage, its message, and what else it states.
pub fn report(percentage: u64, message: Value, extra: Value) -> Value {
    let mut said = json!({ "percentage": percentage, "message": message });
    let Value::Object(extra) = extra else {
        panic!("what else a report states is an object")
    };
    said.as_object_mut().expect("an object").extend(extra);
    said
}

/// Holds that `annotation` says neither who made it, nor with what, nor that
/// it was changed (D11).
pub fn says_nothing_of_its_making(annotation: &Value) {
    for unsaid in [
        "creator",
        "generator",
        "wasAttributedTo",
        "instrument",
        "modified",
    ] {
        assert!(
            annotation.get(unsaid).is_none(),
            "an annotation says `{unsaid}`: {annotation}"
        );
    }
}

/// The selector of `kind` an annotation's target has.
pub fn selector<'a>(annotation: &'a Value, kind: &str) -> Option<&'a Value> {
    annotation["target"]["selector"]
        .as_array()
        .expect("selectors")
        .iter()
        .find(|selector| selector["type"] == kind)
}

/// The words an annotation quotes.
pub fn quoted(annotation: &Value) -> &str {
    selector(annotation, "TextQuoteSelector").expect("a quote")["exact"]
        .as_str()
        .expect("words")
}

/// The offsets an annotation of a text is at.
pub fn position(annotation: &Value) -> (u64, u64) {
    let at = selector(annotation, "TextPositionSelector").expect("a position");
    (
        at["start"].as_u64().expect("a start"),
        at["end"].as_u64().expect("an end"),
    )
}
