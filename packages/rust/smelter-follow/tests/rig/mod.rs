//! A Smelter for a test: a real one, over a transport a test scripts, with its
//! index, its provider and its bytes in the process.
//!
//! What stands in for the Archivist is `World`: what the knowledge base holds,
//! which a test changes as the Archivist does when something is recorded.
//! Each change records an event, and answers it. A test that delivers the
//! event is a Smelter that was following when it happened, and one that does
//! not is a Smelter whose stream missed it: the Smelter reads it from the
//! record when a later event of the resource shows the gap, or when it next
//! sweeps the record.
//!
//! A checksum here is what the Archivist writes: the SHA-256 of the bytes, in
//! lower-case hex. The catalog states it of each resource's bytes as they
//! are.

#![allow(dead_code)]

use std::collections::{BTreeMap, BTreeSet};
use std::future::Future;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use futures::FutureExt;
use futures::future::BoxFuture;
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use tokio::sync::{Notify, watch};
use tokio::task::yield_now;
use xynolog::errors::{BusRequestError, TransportError};
use xynolog::event_bus::EventBus;
use xynolog::read_as;
use xynolog::testing::faulty_transport::FaultyTransport;
use xynolog::timing::ClientTiming;
use xynolog::transport::{
    FailureListener, Failures, Frame, Frames, PendingReply, ResourceHold, Transport,
};
use xynolog::types::{
    AnchoredTextFieldsFormat, AnnotationId, BusFrame, ConnectionState, ConversationId, Envelope,
    GetAnnotationsResponse, ResourceId, StoredEventResponse,
};
use xynolog_core::streams::StreamName;
use xynolog_service::archivist::{AnnotationReads, AnnotationsUnread};
use xynolog_service::content::{Content, ContentReads, ContentUnread};
use xynolog_service::follower::{Cursors, Record, RecordUnread};
use xynolog_smelter_follow::smelter::{Kit, Parts, Smelter, channels};
use xynolog_text::Chunking;
use xynolog_vectors::embedding::{EmbeddingError, EmbeddingProvider, ProviderError};
use xynolog_vectors::store::{
    AnnotationPayload, AnnotationStamp, Declined, EmbeddingChunk, ResourcePayload, ResourceStamp,
    SearchFilter, SearchOptions, StoreError, VectorReader, VectorSearchResult, VectorStore,
};
use xynolog_vectors_drivers::memory::MemoryVectorStore;
use xynolog_vectors_drivers::mock::MockEmbeddingProvider;
use xynolog_vectors_drivers::mock::deterministic_vector;

pub const ADA: &str = "did:web:example.org:users:ada";

/// How wide the vectors of a rig's provider are.
pub const DIMENSIONS: usize = 8;

/// How long a scenario waits for what it waits on before it fails: long past
/// anything the rig takes, so a Smelter that never gets there fails instead
/// of hanging.
pub const AT_MOST: Duration = Duration::from_secs(20);

fn held<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .expect("no test panicked while it held the rig")
}

/// The checksum of some bytes, as the Archivist writes one.
pub fn checksum_of(data: &[u8]) -> String {
    Sha256::digest(data)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// A resource's id, by its name in a scenario.
pub fn id(resource: &str) -> ResourceId {
    ResourceId::new(resource).expect("a scenario's resource names are ids")
}

/// What `future` comes to, failing where it has not come to it within
/// `AT_MOST`.
pub async fn within<T>(future: impl Future<Output = T>) -> T {
    tokio::time::timeout(AT_MOST, future)
        .await
        .expect("it came to pass within the time a scenario is given")
}

/// Give the runtime turns until `holds`, and fail where it does not hold
/// within `AT_MOST`.
pub async fn until(holds: impl Fn() -> bool) {
    tokio::time::timeout(AT_MOST, async {
        while !holds() {
            yield_now().await;
        }
    })
    .await
    .expect("what the scenario waited on did not come");
}

/// Give the Smelter turns enough to go on with whatever it could: what a
/// scenario does before it says something did not happen.
pub async fn a_while() {
    for _ in 0..200 {
        yield_now().await;
    }
}

/// What holds work until it is opened: what a test holds a resource's work
/// open with.
#[derive(Clone)]
pub struct Gate(Arc<watch::Sender<bool>>);

impl Gate {
    pub fn shut() -> Gate {
        Gate(Arc::new(watch::channel(false).0))
    }

    /// Let whatever waits go, and whatever comes after pass at once.
    pub fn open(&self) {
        self.0.send_replace(true);
    }

    pub async fn passed(&self) {
        // The sender lives as long as the gate does.
        let _ = self.0.subscribe().wait_for(|open| *open).await;
    }
}

// ── Writing an anchored text ───────────────────────────────────────────

/// The media type of an anchored text.
pub const ANCHORED_TEXT: &str =
    AnchoredTextFieldsFormat::ApplicationVndXynologAnchoredTextPlusJson.as_str();

/// The bytes of an anchored text that says `words`, each of them a word of
/// one line of a page, got by `method`.
fn saying_by(method: &str, words: &str) -> Vec<u8> {
    let mut placed = Vec::new();
    let mut at = 0;
    for word in words.split(' ') {
        let end = at + word.chars().count();
        if end > at {
            placed.push(json!([72 + 6 * at, 6 * (end - at), at, end]));
        }
        at = end + 1;
    }
    let lines = json!([{"p": 1, "y": 700, "h": 12, "words": placed}]);
    serde_json::to_vec(&json!({"text": words, "lines": lines, "method": method}))
        .expect("an anchored text writes as JSON")
}

/// One that somebody wrote out.
pub fn saying(words: &str) -> Vec<u8> {
    saying_by("transcribed", words)
}

/// One that was read from pixels.
pub fn read_from_pixels(words: &str) -> Vec<u8> {
    saying_by("ocr", words)
}

/// One that says its document was declined, and why.
pub fn declining(reason: &str) -> Vec<u8> {
    serde_json::to_vec(&json!({"declined": reason})).expect("an anchored text writes as JSON")
}

// ── The knowledge base ─────────────────────────────────────────────────

/// What the knowledge base holds, as the Archivist answers it.
#[derive(Default)]
pub struct Held {
    /// Each resource's description, as the catalog answers it. An archived
    /// one states `archived`.
    pub described: BTreeMap<String, Map<String, Value>>,
    pub content: BTreeMap<String, Content>,
    /// Each anchored text, by its resource and the checksum of the bytes it
    /// was read from. A newer one of the same bytes takes its place.
    pub texts: BTreeMap<(String, String), Vec<u8>>,
    /// What the file of an anchored text holds, by its resource and the
    /// checksum the record states of it, where that is not what the record
    /// says.
    pub written_over: BTreeMap<(String, String), Vec<u8>>,
    /// Each resource's annotations, as a view holds them.
    pub annotations: BTreeMap<String, Vec<Value>>,
    /// The resources of which no file can be read.
    pub unread: BTreeSet<String>,
    /// Every resource whose display's bytes were asked for, in order.
    pub read_of: Vec<String>,
    /// Every resource an anchored text of which was asked for, in order.
    pub texts_of: Vec<String>,
    /// Every resource whose annotations were asked for, in order.
    pub annotations_of: Vec<String>,
    /// Each resource's record: the events recorded of it, in order.
    pub events: BTreeMap<String, Vec<Value>>,
    /// How many events each conversation's record has.
    pub conversations: BTreeMap<ConversationId, u64>,
    /// How many times the record's logs were listed.
    pub listings: u64,
}

/// A read that is held: `began` is told when it begins, and it waits until
/// `let_go` is told.
pub struct HeldRead {
    pub began: Arc<Notify>,
    pub let_go: Arc<Notify>,
}

/// What the knowledge base holds, and what reads a resource's bytes, its
/// annotations and the record by position for the Smelter.
#[derive(Default)]
pub struct World {
    held: Mutex<Held>,
    holding: Mutex<Option<HeldRead>>,
    holding_annotations: Mutex<Option<(String, HeldRead)>>,
}

impl HeldRead {
    /// What the one who holds a read keeps, and what the read is given.
    fn both() -> (HeldRead, HeldRead) {
        let (began, let_go) = (Arc::new(Notify::new()), Arc::new(Notify::new()));
        let kept = HeldRead {
            began: began.clone(),
            let_go: let_go.clone(),
        };
        (kept, HeldRead { began, let_go })
    }
}

impl World {
    pub fn held(&self) -> MutexGuard<'_, Held> {
        held(&self.held)
    }

    /// Have the next read of a resource's file wait: what is told when that
    /// read begins, and what lets it go. It is answered with what is held once
    /// it is let go, and every read after it as it comes.
    pub fn hold_the_next_read(&self) -> HeldRead {
        let (kept, given) = HeldRead::both();
        *held(&self.holding) = Some(given);
        kept
    }

    /// Have the next read of this resource's annotations wait with its answer:
    /// it is of what is held when the read begins, whatever changes before it
    /// is let go.
    pub fn hold_the_annotations_of(&self, resource: &str) -> HeldRead {
        let (kept, given) = HeldRead::both();
        *held(&self.holding_annotations) = Some((resource.to_owned(), given));
        kept
    }

    /// The sequence number of the last event the Archivist recorded of a
    /// resource.
    pub fn last_sequence(&self, resource: &str) -> u64 {
        self.held().events.get(resource).map_or(0, Vec::len) as u64
    }

    /// The event the Archivist records of a change, at the next place in its
    /// resource's record.
    fn event(held: &mut Held, kind: &str, resource: &str, payload: Value) -> Value {
        let events = held.events.entry(resource.to_owned()).or_default();
        let sequence = events.len() + 1;
        let event = json!({
            "id": format!("evt-{resource}-{sequence}-{kind}"),
            "type": kind,
            "timestamp": "2020-03-04T05:06:07.000Z",
            "userId": ADA,
            "resourceId": resource,
            "version": 1,
            "payload": payload,
            "metadata": {"sequenceNumber": sequence},
        });
        events.push(event.clone());
        event
    }

    /// The event the Archivist records of a turn whose message is a
    /// resource, in the record of the turn's conversation.
    pub fn turn(&self, conversation: &str, message: &str) -> Value {
        let id = ConversationId::new(conversation).expect("a conversation's id");
        let mut held = self.held();
        let sequence = held.conversations.entry(id).or_default();
        *sequence += 1;
        json!({
            "id": format!("evt-{conversation}-{sequence}"),
            "type": "yield:turn-added",
            "timestamp": "2020-03-04T05:06:07.000Z",
            "userId": ADA,
            "version": 1,
            "payload": {
                "conversationId": conversation,
                "turnId": format!("t-{sequence}"),
                "message": {"resourceId": message, "contentChecksum": checksum_of(b"")},
            },
            "metadata": {"sequenceNumber": *sequence},
        })
    }

    fn types(held: &Held, resource: &str) -> Vec<Value> {
        held.described[resource]["entityTypes"]
            .as_array()
            .expect("a description states its entity types")
            .clone()
    }

    /// The representations of a resource whose display is `display`, which is
    /// listed last: what is beside its display, and the anchored text that was
    /// read from the display's bytes, where there is one.
    fn shown(held: &Held, resource: &str, display: Value) -> Vec<Value> {
        let mut shown: Vec<Value> = held
            .described
            .get(resource)
            .and_then(|described| described["representations"].as_array())
            .into_iter()
            .flatten()
            .filter(|each| each["rel"] != "display" && each["rel"] != "anchored-text")
            .cloned()
            .collect();
        let read_from = display["checksum"]
            .as_str()
            .expect("a display states its checksum")
            .to_owned();
        if let Some(text) = held.texts.get(&(resource.to_owned(), read_from.clone())) {
            shown.push(World::text_of(text, &read_from));
        }
        shown.push(display);
        shown
    }

    /// An anchored text as a representation: `text`, read from the bytes of
    /// checksum `read_from`.
    fn text_of(text: &[u8], read_from: &str) -> Value {
        json!({
            "rel": "anchored-text",
            "mediaType": ANCHORED_TEXT,
            "checksum": checksum_of(text),
            "contentChecksum": read_from,
            "byteSize": text.len(),
        })
    }

    /// Give a resource an anchored text of the bytes it has
    /// (`yield:representation-added`).
    pub fn add_text(&self, resource: &str, text: &[u8]) -> Value {
        let read_from = checksum_of(&self.held().content[resource].data);
        self.add_text_of(resource, &read_from, text)
    }

    /// Give a resource an anchored text of the bytes of this checksum, which
    /// it has or had. Its description shows the one of the bytes it has.
    pub fn add_text_of(&self, resource: &str, read_from: &str, text: &[u8]) -> Value {
        let mut held = self.held();
        held.texts
            .insert((resource.to_owned(), read_from.to_owned()), text.to_vec());
        let display = held.described[resource]["representations"]
            .as_array()
            .and_then(|shown| shown.iter().find(|each| each["rel"] == "display"))
            .expect("a resource with text has a display")
            .clone();
        let shown = World::shown(&held, resource, display);
        held.described
            .get_mut(resource)
            .expect("a resource")
            .insert("representations".into(), json!(shown));
        let added = World::text_of(text, read_from);
        World::event(
            &mut held,
            "yield:representation-added",
            resource,
            json!({"representation": added}),
        )
    }

    /// Give a resource a file beside its display, listed before it
    /// (`yield:representation-added`).
    pub fn add_file(&self, resource: &str, data: &[u8], content_type: &str) -> Value {
        let mut held = self.held();
        let added = json!({"rel": "source", "mediaType": content_type, "checksum": checksum_of(data), "byteSize": data.len()});
        held.described
            .get_mut(resource)
            .expect("a resource")
            .get_mut("representations")
            .and_then(Value::as_array_mut)
            .expect("a description states its representations")
            .insert(0, added.clone());
        World::event(
            &mut held,
            "yield:representation-added",
            resource,
            json!({"representation": added}),
        )
    }

    /// Give a resource these bytes: a new resource (`yield:created`), or new
    /// bytes for one there is (`yield:updated`).
    pub fn put(&self, resource: &str, data: &[u8], content_type: &str) -> Value {
        let mut held = self.held();
        let there = held.described.contains_key(resource);
        let types = if there {
            World::types(&held, resource)
        } else {
            Vec::new()
        };
        let archived = there && held.described[resource].get("archived") == Some(&json!(true));
        held.content.insert(
            resource.to_owned(),
            Content {
                data: data.to_vec(),
                content_type: content_type.to_owned(),
            },
        );
        let checksum = checksum_of(data);
        let display = json!({"rel": "display", "mediaType": content_type, "checksum": checksum, "byteSize": data.len()});
        let representations = World::shown(&held, resource, display);
        let Value::Object(mut described) = json!({
            "@context": "https://schema.org",
            "@id": resource,
            "name": format!("Name of {resource}"),
            "representations": representations,
            "entityTypes": types,
        }) else {
            unreachable!("a description is an object")
        };
        if archived {
            described.insert("archived".into(), json!(true));
        }
        held.described.insert(resource.to_owned(), described);
        if there {
            return World::event(
                &mut held,
                "yield:updated",
                resource,
                json!({"contentChecksum": checksum}),
            );
        }
        let ada = json!({"@type": "Person", "@id": ADA});
        World::event(
            &mut held,
            "yield:created",
            resource,
            json!({
                "name": format!("Name of {resource}"),
                "format": content_type,
                "contentChecksum": checksum,
                "generator": ada,
                "creator": ada,
                "wasAttributedTo": ada,
            }),
        )
    }

    pub fn tag(&self, resource: &str, entity_type: &str) -> Value {
        let mut held = self.held();
        let mut types = World::types(&held, resource);
        types.push(json!(entity_type));
        held.described
            .get_mut(resource)
            .expect("a resource")
            .insert("entityTypes".into(), json!(types));
        World::event(
            &mut held,
            "mark:entity-tag-added",
            resource,
            json!({"entityType": entity_type}),
        )
    }

    pub fn archive(&self, resource: &str) -> Value {
        let mut held = self.held();
        held.described
            .get_mut(resource)
            .expect("a resource")
            .insert("archived".into(), json!(true));
        World::event(&mut held, "mark:archived", resource, json!({}))
    }

    pub fn unarchive(&self, resource: &str) -> Value {
        let mut held = self.held();
        held.described
            .get_mut(resource)
            .expect("a resource")
            .remove("archived");
        World::event(&mut held, "mark:unarchived", resource, json!({}))
    }

    /// Make a resource that is a copy of another: the other's bytes and entity
    /// types, under an id of its own (`yield:cloned`).
    pub fn clone_of(&self, resource: &str, parent: &str) -> Value {
        let mut held = self.held();
        let copied = held.content[parent].clone();
        let checksum = checksum_of(&copied.data);
        let types = World::types(&held, parent);
        let Value::Object(described) = json!({
            "@context": "https://schema.org",
            "@id": resource,
            "name": format!("Name of {resource}"),
            "representations": [{"rel": "display", "mediaType": copied.content_type, "checksum": checksum, "byteSize": copied.data.len()}],
            "entityTypes": types,
        }) else {
            unreachable!("a description is an object")
        };
        held.described.insert(resource.to_owned(), described);
        let format = copied.content_type.clone();
        held.content.insert(resource.to_owned(), copied);
        let ada = json!({"@type": "Person", "@id": ADA});
        World::event(
            &mut held,
            "yield:cloned",
            resource,
            json!({
                "name": format!("Name of {resource}"),
                "format": format,
                "contentChecksum": checksum,
                "parentResourceId": parent,
                "generator": ada,
                "creator": ada,
                "wasAttributedTo": ada,
            }),
        )
    }

    /// Take a resource and its annotations out of the knowledge base, with no
    /// event: a resource that is gone. Its record stays.
    pub fn forget(&self, resource: &str) {
        let mut held = self.held();
        held.described.remove(resource);
        held.content.remove(resource);
        held.annotations.remove(resource);
    }

    /// Record an event of a kind that changes nothing an index is made of.
    pub fn recorded(&self, kind: &str, resource: &str) -> Value {
        World::event(&mut self.held(), kind, resource, json!({}))
    }

    pub fn untag(&self, resource: &str, entity_type: &str) -> Value {
        let mut held = self.held();
        let types: Vec<Value> = World::types(&held, resource)
            .into_iter()
            .filter(|each| each != entity_type)
            .collect();
        held.described
            .get_mut(resource)
            .expect("a resource")
            .insert("entityTypes".into(), json!(types));
        World::event(
            &mut held,
            "mark:entity-tag-removed",
            resource,
            json!({"entityType": entity_type}),
        )
    }

    /// Give an annotation these entity types in place of those its body
    /// states (`mark:body-updated`). The event carries what the Archivist
    /// records of it: each item the body had is removed, and one is added for
    /// each of these.
    pub fn retag(&self, resource: &str, annotation: &str, tags: &[&str]) -> Value {
        let mut held = self.held();
        let on_it = held
            .annotations
            .get_mut(resource)
            .expect("annotations on the resource");
        let was = on_it
            .iter_mut()
            .find(|each| each["id"] == annotation)
            .expect("the annotation is on the resource");
        let mut operations: Vec<Value> = was
            .get("body")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .map(|item| json!({"op": "remove", "item": item}))
            .collect();
        let body: Vec<Value> = tags
            .iter()
            .map(|tag| json!({"type": "TextualBody", "value": tag, "purpose": "tagging"}))
            .collect();
        operations.extend(body.iter().map(|item| json!({"op": "add", "item": item})));
        let stated = was.as_object_mut().expect("an annotation is an object");
        // One whose body states nothing has no body: there is no empty list of bodies.
        if body.is_empty() {
            stated.remove("body");
        } else {
            stated.insert("body".into(), json!(body));
        }
        World::event(
            &mut held,
            "mark:body-updated",
            resource,
            json!({"annotationId": annotation, "operations": operations}),
        )
    }

    /// Take an annotation off a resource (`mark:removed`).
    pub fn unannotate(&self, resource: &str, annotation: &str) -> Value {
        let mut held = self.held();
        if let Some(on_it) = held.annotations.get_mut(resource) {
            on_it.retain(|each| each["id"] != annotation);
        }
        World::event(
            &mut held,
            "mark:removed",
            resource,
            json!({"annotationId": annotation}),
        )
    }

    /// Put an annotation on a resource (`mark:added`). It quotes `quote`, or
    /// annotates the resource whole when that is `None`.
    pub fn annotate(
        &self,
        resource: &str,
        annotation: &str,
        quote: Option<&str>,
        tags: &[&str],
    ) -> Value {
        self.annotate_as(resource, annotation, quote, "linking", tags)
    }

    /// The same, of an annotation of this motivation.
    pub fn annotate_as(
        &self,
        resource: &str,
        annotation: &str,
        quote: Option<&str>,
        motivation: &str,
        tags: &[&str],
    ) -> Value {
        let target = match quote {
            None => json!(resource),
            Some(exact) => {
                json!({"source": resource, "selector": {"type": "TextQuoteSelector", "exact": exact}})
            }
        };
        let mut stated = json!({
            "@context": "http://www.w3.org/ns/anno.jsonld",
            "type": "Annotation",
            "id": annotation,
            "motivation": motivation,
            "target": target,
            "creator": {"@type": "Person", "@id": ADA},
            "created": "2020-03-04T05:06:07.000Z",
        });
        if !tags.is_empty() {
            stated["body"] = tags
                .iter()
                .map(|tag| json!({"type": "TextualBody", "value": tag, "purpose": "tagging"}))
                .collect();
        }
        let mut held = self.held();
        held.annotations
            .entry(resource.to_owned())
            .or_default()
            .push(stated.clone());
        World::event(
            &mut held,
            "mark:added",
            resource,
            json!({"annotation": stated}),
        )
    }

    /// The catalog's resources, by what a request states of `archived`.
    pub fn catalog(&self, archived: Option<bool>) -> Vec<Value> {
        self.held()
            .described
            .values()
            .filter(|described| {
                archived.is_none_or(|archived| {
                    (described.get("archived") == Some(&json!(true))) == archived
                })
            })
            .map(|described| Value::Object(described.clone()))
            .collect()
    }
}

impl ContentReads for World {
    async fn read(
        &self,
        resource_id: &ResourceId,
        checksum: Option<&str>,
    ) -> Result<Content, ContentUnread> {
        let resource = resource_id.as_str().to_owned();
        let holding = held(&self.holding).take();
        if let Some(HeldRead { began, let_go }) = holding {
            began.notify_one();
            let_go.notified().await;
        }
        // A read is counted once it is let go: a held read is none yet.
        match checksum {
            None => self.held().read_of.push(resource.clone()),
            Some(_) => self.held().texts_of.push(resource.clone()),
        }
        // A real read waits on a request, and so gives up its turn.
        yield_now().await;
        let held = self.held();
        if held.unread.contains(&resource) {
            return Err(ContentUnread::Failed(format!(
                "the bytes of {resource} could not be read"
            )));
        }
        let absent = || ContentUnread::Absent(format!("the Archivist has no bytes for {resource}"));
        let Some(checksum) = checksum else {
            return held.content.get(&resource).cloned().ok_or_else(absent);
        };
        // The one the description shows: another of the resource's, and one of bytes it had before, is not
        // served by its checksum.
        held.described
            .get(&resource)
            .and_then(|described| described["representations"].as_array())
            .into_iter()
            .flatten()
            .find(|shown| shown["rel"] == "anchored-text" && shown["checksum"] == checksum)
            .ok_or_else(absent)?;
        let written_over = held
            .written_over
            .get(&(resource.clone(), checksum.to_owned()));
        let data = written_over
            .or_else(|| {
                held.texts
                    .values()
                    .find(|text| checksum_of(text) == checksum)
            })
            .expect("a text that is shown is held")
            .clone();
        Ok(Content {
            data,
            content_type: ANCHORED_TEXT.to_owned(),
        })
    }
}

impl AnnotationReads for World {
    async fn read_annotations(
        &self,
        resource_id: &ResourceId,
    ) -> Result<GetAnnotationsResponse, AnnotationsUnread> {
        let resource = resource_id.as_str().to_owned();
        self.held().annotations_of.push(resource.clone());
        // A real read waits on a request, and so gives up its turn.
        yield_now().await;
        let on_it = {
            let held = self.held();
            if !held.described.contains_key(&resource) {
                return Err(AnnotationsUnread(format!(
                    "the Archivist has no annotations of {resource}: the record holds no such resource"
                )));
            }
            held.annotations.get(&resource).cloned().unwrap_or_default()
        };
        let holding = held(&self.holding_annotations).take_if(|(held, _)| *held == resource);
        if let Some((_, HeldRead { began, let_go })) = holding {
            began.notify_one();
            let_go.notified().await;
        }
        let total = on_it.len();
        Ok(read_as(json!({"annotations": on_it, "total": total}))
            .expect("a view's annotations are annotations"))
    }
}

impl Record for World {
    async fn logs(&self) -> Result<BTreeMap<StreamName, u64>, RecordUnread> {
        let mut held = self.held();
        held.listings += 1;
        Ok(held
            .events
            .iter()
            .map(|(resource, events)| {
                let id = ResourceId::new(resource).expect("a resource's id");
                (StreamName::Resource(id), events.len() as u64)
            })
            .chain(
                held.conversations
                    .iter()
                    .map(|(id, events)| (StreamName::Conversation(id.clone()), *events)),
            )
            .collect())
    }

    async fn after(
        &self,
        log: &StreamName,
        sequence: u64,
    ) -> Result<Vec<StoredEventResponse>, RecordUnread> {
        // A real read waits on a request, and so gives up its turn.
        yield_now().await;
        let held = self.held();
        let StreamName::Resource(id) = log else {
            panic!("a Smelter follows no log but a resource's: {log}");
        };
        let events = &held.events[id.as_str()];
        Ok(events[sequence as usize..]
            .iter()
            .map(|event| read_as(event.clone()).expect("the Archivist records events"))
            .collect())
    }
}

// ── The provider ───────────────────────────────────────────────────────

/// A provider in the process that answers each text with the vector worked
/// out from it, and keeps what it was asked. While `failing` it answers no
/// request.
#[derive(Clone, Default)]
pub struct Provider {
    asked: Arc<Mutex<Vec<Vec<String>>>>,
    failing: Arc<AtomicBool>,
    held: Arc<Mutex<Option<Gate>>>,
}

impl Provider {
    /// The texts of each request, in order.
    pub fn asked(&self) -> Vec<Vec<String>> {
        held(&self.asked).clone()
    }

    /// Every text it was asked to embed, in order.
    pub fn texts(&self) -> Vec<String> {
        self.asked().concat()
    }

    pub fn fail(&self, failing: bool) {
        self.failing.store(failing, Ordering::SeqCst);
    }

    /// Forget what it was asked so far.
    pub fn forget_asked(&self) {
        held(&self.asked).clear();
    }

    /// Have every request wait, once asked, until the gate answered is
    /// opened.
    pub fn hold(&self) -> Gate {
        let gate = Gate::shut();
        *held(&self.held) = Some(gate.clone());
        gate
    }
}

impl EmbeddingProvider for Provider {
    async fn embed_query(&self, text: &str) -> Result<Vec<f64>, EmbeddingError> {
        let mut vectors = self.embed_documents(&[text.to_owned()]).await?;
        Ok(vectors.remove(0))
    }

    async fn embed_documents(&self, texts: &[String]) -> Result<Vec<Vec<f64>>, EmbeddingError> {
        held(&self.asked).push(texts.to_vec());
        let gate = held(&self.held).clone();
        if let Some(gate) = gate {
            gate.passed().await;
        }
        if self.failing.load(Ordering::SeqCst) {
            return Err(EmbeddingError::Provider(ProviderError {
                provider: "ollama",
                status: Some(500),
                reached: true,
                model: "rig".to_owned(),
                body: "the rig's provider is failing".to_owned(),
                slice: None,
            }));
        }
        MockEmbeddingProvider::new(DIMENSIONS)
            .embed_documents(texts)
            .await
    }

    async fn dimensions(&self) -> Result<usize, EmbeddingError> {
        Ok(DIMENSIONS)
    }
}

// ── The index ──────────────────────────────────────────────────────────

/// An index in the process, which fails to write the points of the resources
/// a test names, or to finish being made anew, as a database that does not
/// answer; and tells a test each time what it holds is listed.
#[derive(Default)]
pub struct Index {
    pub memory: MemoryVectorStore,
    refusing: Mutex<BTreeSet<String>>,
    uncounted: AtomicBool,
    unfinished: AtomicBool,
    on_listing: Mutex<Option<Box<dyn Fn() + Send + Sync>>>,
}

impl Index {
    /// Fail every write of this resource's points from now on.
    pub fn refuse(&self, resource: &str) {
        held(&self.refusing).insert(resource.to_owned());
    }

    /// Fail every count of its points from now on, as a database that does
    /// not answer.
    pub fn refuse_counting(&self) {
        self.uncounted.store(true, Ordering::SeqCst);
    }

    /// Fail each time it is made anew from now on, once it is empty and
    /// states its stamp, as a database that does not do the last it is asked.
    pub fn refuse_once_made_anew(&self) {
        self.unfinished.store(true, Ordering::SeqCst);
    }

    /// Call `told` each time the stamps of its resources' or annotations'
    /// points are listed.
    pub fn when_listed(&self, told: impl Fn() + Send + Sync + 'static) {
        *held(&self.on_listing) = Some(Box::new(told));
    }

    fn listed(&self) {
        if let Some(told) = held(&self.on_listing).as_ref() {
            told();
        }
    }
}

impl VectorReader for Index {
    async fn search_resources(
        &self,
        embedding: &[f64],
        options: &SearchOptions,
    ) -> Result<Vec<VectorSearchResult>, StoreError> {
        self.memory.search_resources(embedding, options).await
    }

    async fn search_annotations(
        &self,
        embedding: &[f64],
        options: &SearchOptions,
    ) -> Result<Vec<VectorSearchResult>, StoreError> {
        self.memory.search_annotations(embedding, options).await
    }

    async fn search_by_resource(
        &self,
        resource_id: &ResourceId,
        options: &SearchOptions,
    ) -> Result<Vec<VectorSearchResult>, StoreError> {
        self.memory.search_by_resource(resource_id, options).await
    }

    async fn get_resource_stamp(
        &self,
        resource_id: &ResourceId,
    ) -> Result<Option<ResourceStamp>, StoreError> {
        self.memory.get_resource_stamp(resource_id).await
    }

    async fn get_declined(&self, resource_id: &ResourceId) -> Result<Option<Declined>, StoreError> {
        self.memory.get_declined(resource_id).await
    }
}

impl VectorStore for Index {
    async fn upsert_resource_vectors(
        &self,
        resource_id: &ResourceId,
        chunks: &[EmbeddingChunk],
        payload: &ResourcePayload,
    ) -> Result<(), StoreError> {
        if held(&self.refusing).contains(resource_id.as_str()) {
            return Err(StoreError::Unreached(
                "the database did not answer".to_owned(),
            ));
        }
        self.memory
            .upsert_resource_vectors(resource_id, chunks, payload)
            .await
    }

    async fn update_resource_entity_types(
        &self,
        resource_id: &ResourceId,
        entity_types: &[String],
    ) -> Result<(), StoreError> {
        self.memory
            .update_resource_entity_types(resource_id, entity_types)
            .await
    }

    async fn upsert_annotation_vector(
        &self,
        embedding: &[f64],
        payload: &AnnotationPayload,
    ) -> Result<(), StoreError> {
        self.memory
            .upsert_annotation_vector(embedding, payload)
            .await
    }

    async fn update_annotation_entity_types(
        &self,
        annotation_id: &AnnotationId,
        entity_types: &[String],
    ) -> Result<(), StoreError> {
        self.memory
            .update_annotation_entity_types(annotation_id, entity_types)
            .await
    }

    async fn delete_resource_vectors(&self, resource_id: &ResourceId) -> Result<(), StoreError> {
        self.memory.delete_resource_vectors(resource_id).await
    }

    async fn delete_annotation_vector(
        &self,
        annotation_id: &AnnotationId,
    ) -> Result<(), StoreError> {
        self.memory.delete_annotation_vector(annotation_id).await
    }

    async fn delete_annotation_vectors_for_resource(
        &self,
        resource_id: &ResourceId,
    ) -> Result<(), StoreError> {
        self.memory
            .delete_annotation_vectors_for_resource(resource_id)
            .await
    }

    async fn decline_resource(
        &self,
        resource_id: &ResourceId,
        declined: &Declined,
    ) -> Result<(), StoreError> {
        self.memory.decline_resource(resource_id, declined).await
    }

    async fn make_anew(&self, stamp: &BTreeMap<String, Value>) -> Result<(), StoreError> {
        self.memory.make_anew(stamp).await?;
        if self.unfinished.load(Ordering::SeqCst) {
            return Err(StoreError::Unreached(
                "the database did not answer".to_owned(),
            ));
        }
        Ok(())
    }

    async fn count(&self) -> Result<u64, StoreError> {
        if self.uncounted.load(Ordering::SeqCst) {
            return Err(StoreError::Unreached(
                "the database did not answer".to_owned(),
            ));
        }
        self.memory.count().await
    }

    async fn list_resource_stamps(
        &self,
    ) -> Result<BTreeMap<ResourceId, ResourceStamp>, StoreError> {
        self.listed();
        self.memory.list_resource_stamps().await
    }

    async fn list_annotation_stamps(
        &self,
    ) -> Result<BTreeMap<AnnotationId, AnnotationStamp>, StoreError> {
        self.listed();
        self.memory.list_annotation_stamps().await
    }

    async fn list_declined(&self) -> Result<BTreeMap<ResourceId, Declined>, StoreError> {
        self.memory.list_declined().await
    }

    async fn index_stamp(&self) -> Result<Option<BTreeMap<String, Value>>, StoreError> {
        self.memory.index_stamp().await
    }
}

/// What an annotation's point says: its resource, the text it quotes, its
/// entity types, and whether that text was read from pixels.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AnnotationPoint {
    pub resource: String,
    pub text: String,
    pub entity_types: Vec<String>,
    pub machine_read: bool,
}

/// An annotation's point, by what a scenario names of it.
pub fn point(
    resource: &str,
    text: &str,
    entity_types: &[&str],
    machine_read: bool,
) -> AnnotationPoint {
    AnnotationPoint {
        resource: resource.to_owned(),
        text: text.to_owned(),
        entity_types: entity_types.iter().map(|each| (*each).to_owned()).collect(),
        machine_read,
    }
}

/// Everything an index holds, in a form two indexes can be compared by.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Indexed {
    /// The stamp of each resource that has points.
    pub stamps: BTreeMap<String, ResourceStamp>,
    /// The texts of each such resource's points, sorted.
    pub chunks: BTreeMap<String, Vec<String>>,
    /// Each annotation's point, by the annotation's id.
    pub annotations: BTreeMap<String, AnnotationPoint>,
    /// What the index remembers of each resource it declined.
    pub declined: BTreeMap<String, Declined>,
}

/// Everything an index holds, read through what a store answers.
pub async fn held_by(index: &MemoryVectorStore) -> Indexed {
    let failed = "the index in the process answers";
    let everything = |filter| SearchOptions {
        limit: 100_000,
        score_threshold: None,
        filter,
    };
    let any_vector = deterministic_vector("anything", DIMENSIONS);
    let mut stamps = BTreeMap::new();
    let mut chunks = BTreeMap::new();
    for (resource, stamp) in index.list_resource_stamps().await.expect(failed) {
        let filter = SearchFilter {
            resource_id: Some(resource.clone()),
            ..SearchFilter::default()
        };
        let found = index
            .search_resources(&any_vector, &everything(Some(filter)))
            .await
            .expect(failed);
        let mut texts: Vec<String> = found.into_iter().map(|result| result.text).collect();
        texts.sort();
        chunks.insert(resource.as_str().to_owned(), texts);
        stamps.insert(resource.as_str().to_owned(), stamp);
    }
    let mut annotations = BTreeMap::new();
    for result in index
        .search_annotations(&any_vector, &everything(None))
        .await
        .expect(failed)
    {
        let annotation = result
            .annotation_id
            .expect("an annotation's point names it");
        annotations.insert(
            annotation.as_str().to_owned(),
            AnnotationPoint {
                resource: result.resource_id.as_str().to_owned(),
                text: result.text,
                entity_types: result.entity_types.unwrap_or_default(),
                machine_read: result.machine_read,
            },
        );
    }
    // What the index lists of each annotation's point is what a search answers of it.
    let listed: BTreeMap<String, (Option<String>, Vec<String>)> = index
        .list_annotation_stamps()
        .await
        .expect(failed)
        .into_iter()
        .map(|(annotation, stamp)| {
            (
                annotation.as_str().to_owned(),
                (
                    stamp
                        .resource_id
                        .map(|resource| resource.as_str().to_owned()),
                    stamp.entity_types,
                ),
            )
        })
        .collect();
    let searched: BTreeMap<String, (Option<String>, Vec<String>)> = annotations
        .iter()
        .map(|(annotation, point)| {
            (
                annotation.clone(),
                (Some(point.resource.clone()), point.entity_types.clone()),
            )
        })
        .collect();
    assert_eq!(listed, searched);
    let declined: BTreeMap<String, Declined> = index
        .list_declined()
        .await
        .expect(failed)
        .into_iter()
        .map(|(resource, what)| (resource.as_str().to_owned(), what))
        .collect();
    // An index holds a resource's points or remembers its decline, and never both.
    assert!(
        stamps
            .keys()
            .all(|resource| !declined.contains_key(resource))
    );
    Indexed {
        stamps,
        chunks,
        annotations,
        declined,
    }
}

// ── The transport ──────────────────────────────────────────────────────

/// What is done before each `smelt:settled` is sent: where it fails, the
/// signal is not sent, and the failure is what sending it came to.
pub type BeforeSignal =
    Arc<dyn Fn() -> BoxFuture<'static, Result<(), TransportError>> + Send + Sync>;

/// The scripted transport, with what a test has done before each signal the
/// Smelter sends.
pub struct RigTransport {
    pub faulty: FaultyTransport,
    before_signal: Mutex<Option<BeforeSignal>>,
}

impl RigTransport {
    pub fn before_each_signal(&self, first: BeforeSignal) {
        *held(&self.before_signal) = Some(first);
    }
}

impl Transport for RigTransport {
    fn base_url(&self) -> &str {
        self.faulty.base_url()
    }

    fn emit<'a>(
        &'a self,
        channel: &'a str,
        payload: Map<String, Value>,
        envelope: Envelope,
    ) -> BoxFuture<'a, Result<Option<u64>, TransportError>> {
        let first = held(&self.before_signal)
            .clone()
            .filter(|_| channel == "smelt:settled");
        async move {
            if let Some(first) = first {
                first().await?;
            }
            self.faulty.emit(channel, payload, envelope).await
        }
        .boxed()
    }

    fn frames(&self, channel: &str) -> Result<Frames, BusRequestError> {
        self.faulty.frames(channel)
    }

    fn is_subscribed(&self, channel: &str) -> bool {
        self.faulty.is_subscribed(channel)
    }

    fn subscribe_to_resource(&self, resource_id: &ResourceId) -> ResourceHold {
        self.faulty.subscribe_to_resource(resource_id)
    }

    fn state(&self) -> watch::Receiver<ConnectionState> {
        self.faulty.state()
    }

    fn failures(&self) -> Failures {
        self.faulty.failures()
    }

    fn tell_failures_to(&self, listener: FailureListener) {
        self.faulty.tell_failures_to(listener)
    }

    fn track_reply(&self, correlation_id: &str, reply_channels: &[&str]) -> PendingReply {
        self.faulty.track_reply(correlation_id, reply_channels)
    }

    fn bridge_into(&self, bus: Arc<EventBus>) {
        self.faulty.bridge_into(bus)
    }

    fn close(&self) -> BoxFuture<'_, ()> {
        self.faulty.close()
    }
}

// ── The rig ────────────────────────────────────────────────────────────

pub struct RigKit;

impl Kit for RigKit {
    type Index = Index;
    type Provider = Provider;
    type Archivist = World;
}

/// A directory of the test's own, for its cursors.
pub fn directory() -> PathBuf {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let directory = std::env::temp_dir().join(format!(
        "xynolog-smelter-follow-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&directory).expect("a temporary directory");
    directory
}

/// What a rig is made with.
pub struct Setup {
    pub chunking: Chunking,
    /// Its embedding provider: one a test holds before the Smelter starts.
    pub provider: Provider,
    /// The operations the Archivist fails to answer from the start.
    pub failing: BTreeSet<String>,
}

impl Default for Setup {
    fn default() -> Setup {
        Setup {
            chunking: Chunking::new(512, 64).expect("512 tokens cut a text"),
            provider: Provider::default(),
            failing: BTreeSet::new(),
        }
    }
}

/// What a Smelter goes on with when it is stopped and started again: its
/// knowledge base, index and cursors.
#[derive(Clone)]
pub struct Kept {
    pub world: Arc<World>,
    pub index: Arc<Index>,
    pub cursors: PathBuf,
}

impl Kept {
    /// A knowledge base and an index that are new.
    pub fn new(world: Arc<World>) -> Kept {
        Kept {
            world,
            index: Arc::new(Index::default()),
            cursors: directory().join("cursors.json"),
        }
    }
}

/// A Smelter that is following from `start` to `close`, and what it is made
/// of.
pub struct Rig {
    pub world: Arc<World>,
    pub index: Arc<Index>,
    pub provider: Provider,
    pub transport: Arc<RigTransport>,
    /// The operations nobody answers: each is refused as a peer that is not
    /// there.
    pub unanswered: Arc<Mutex<BTreeSet<String>>>,
    /// The operations that are answered with a failure of the Archivist's
    /// own.
    pub failing: Arc<Mutex<BTreeSet<String>>>,
    pub cursors: PathBuf,
    pub smelter: Smelter<RigKit>,
}

/// What the Archivist answers a request with, from what the world holds.
fn answer(
    world: &World,
    operation: &str,
    payload: &Map<String, Value>,
) -> Result<Option<Value>, String> {
    if operation == "browse:resources-requested" {
        let offset = payload["offset"].as_u64().expect("a page's offset");
        let limit = payload["limit"].as_u64().expect("a page's limit");
        let listed = world.catalog(payload.get("archived").and_then(Value::as_bool));
        let page: Vec<Value> = listed
            .iter()
            .skip(offset as usize)
            .take(limit as usize)
            .cloned()
            .collect();
        return Ok(Some(
            json!({"resources": page, "total": listed.len(), "offset": offset, "limit": limit}),
        ));
    }
    let resource = payload["resourceId"]
        .as_str()
        .expect("a request names its resource");
    if operation == "browse:resource-requested" {
        let described = world.held().described[resource].clone();
        return Ok(Some(
            json!({"resource": described, "lastSequence": world.last_sequence(resource)}),
        ));
    }
    panic!("the Smelter asked {operation}, which it is not to");
}

impl Rig {
    /// A Smelter over a new knowledge base and index, started: once
    /// its start has listed the record, what the knowledge base holds by
    /// then is what its start takes, and what a test records after that is
    /// new to it.
    pub async fn start(setup: Setup) -> Rig {
        Rig::start_on(Arc::new(World::default()), setup).await
    }

    /// A Smelter started over a knowledge base a test filled first: one the
    /// Smelter starts over.
    pub async fn start_on(world: Arc<World>, setup: Setup) -> Rig {
        Rig::start_with(Kept::new(world), setup).await
    }

    /// A Smelter started over what an earlier one kept.
    pub async fn start_with(kept: Kept, setup: Setup) -> Rig {
        let Kept {
            world,
            index,
            cursors,
        } = kept;
        let unanswered: Arc<Mutex<BTreeSet<String>>> = Arc::default();
        let failing = Arc::new(Mutex::new(setup.failing));
        let answering = world.clone();
        let faulty =
            FaultyTransport::answering(&channels(), Vec::new(), move |operation, payload| {
                answer(&answering, operation, payload)
            });
        let (refusing, unknown, failed) = (world.clone(), unanswered.clone(), failing.clone());
        faulty.refuse_when(move |operation, payload| {
            if held(&unknown).contains(operation) {
                return Some(json!({"code": "peer-unavailable", "message": "nothing answers"}));
            }
            if held(&failed).contains(operation) {
                return Some(
                    json!({"code": "internal", "message": format!("the Archivist could not answer {operation}")}),
                );
            }
            let named = payload.get("resourceId").and_then(Value::as_str);
            if operation == "browse:resource-requested"
                && named.is_none_or(|named| !refusing.held().described.contains_key(named))
            {
                return Some(
                    json!({"code": "not-found", "message": format!("no resource {named:?}")}),
                );
            }
            None
        });
        let transport = Arc::new(RigTransport {
            faulty,
            before_signal: Mutex::default(),
        });
        let provider = setup.provider;
        let listed = world.held().listings;
        let smelter = Smelter::start(Parts::<RigKit> {
            index: index.clone(),
            provider: Arc::new(provider.clone()),
            archivist: world.clone(),
            transport: transport.clone() as Arc<dyn Transport>,
            timing: ClientTiming::default(),
            cursors: Cursors::new(cursors.clone()),
            chunking: setup.chunking,
        });
        // The rig's stream is open from the first: the Smelter's start lists the record at its first turns.
        until(|| world.held().listings > listed).await;
        Rig {
            world,
            index,
            provider,
            transport,
            unanswered,
            failing,
            cursors,
            smelter,
        }
    }

    /// What this Smelter's knowledge base, index and cursors are, for
    /// one started after it.
    pub fn kept(&self) -> Kept {
        Kept {
            world: self.world.clone(),
            index: self.index.clone(),
            cursors: self.cursors.clone(),
        }
    }

    /// Everything the index holds.
    pub async fn indexed(&self) -> Indexed {
        held_by(&self.index.memory).await
    }

    pub async fn close(self) {
        tokio::time::timeout(AT_MOST, async {
            self.smelter.close().await;
            self.transport.close().await;
        })
        .await
        .expect("the Smelter closed");
    }

    /// Deliver events to the Smelter, as the bus does: each on the channel
    /// of its type.
    pub fn deliver(&self, events: &[Value]) {
        for stored in events {
            let kind = stored["type"].as_str().expect("an event states its type");
            let Value::Object(payload) = stored.clone() else {
                unreachable!("an event is an object")
            };
            self.transport.faulty.deliver(Frame {
                bus_frame: BusFrame::new(kind, payload),
                trace: None,
                stream_id: None,
            });
        }
    }

    /// Events that were recorded while the Smelter was following: delivered,
    /// and applied.
    pub async fn happened(&self, events: &[Value]) {
        self.deliver(events);
        self.settled().await;
    }

    /// Wait until the Smelter's start has taken what the record held, its
    /// reconcile of what had no cursor among it, and has settled.
    pub async fn started(&self) {
        tokio::time::timeout(AT_MOST, self.smelter.swept())
            .await
            .expect("the start swept the record");
        self.settled().await;
    }

    /// Drop the Smelter's stream and open it again, and wait until the sweep
    /// that follows has taken what the record holds.
    pub async fn reopened(&self) {
        for state in [
            ConnectionState::Reconnecting,
            ConnectionState::Connecting,
            ConnectionState::Open,
        ] {
            self.transport.faulty.set_state(state);
            yield_now().await;
        }
        self.settled().await;
    }

    /// Wait until the Smelter has applied every event delivered so far.
    pub async fn settled(&self) {
        tokio::time::timeout(AT_MOST, async {
            for _ in 0..3 {
                // An event is taken up a turn or two after it is delivered, and a reply is delivered a turn
                // after it is sent.
                for _ in 0..20 {
                    yield_now().await;
                }
                self.smelter.settled().await;
            }
        })
        .await
        .expect("the Smelter settled");
    }

    /// What the Smelter emitted on a channel.
    pub fn answered(&self, channel: &str) -> Vec<BusFrame> {
        self.transport
            .faulty
            .emitted()
            .into_iter()
            .map(|frame| frame.bus_frame)
            .filter(|frame| frame.channel == channel)
            .collect()
    }

    /// The payload of each request of an operation the Smelter made, in
    /// order.
    pub fn asked(&self, operation: &str) -> Vec<Map<String, Value>> {
        self.transport
            .faulty
            .request_log()
            .into_iter()
            .filter(|entry| entry.channel == operation)
            .map(|entry| entry.payload)
            .collect()
    }

    /// Each decision the Smelter signalled, in the order it did.
    pub fn signals(&self) -> Vec<Signal> {
        self.answered("smelt:settled")
            .into_iter()
            .map(|frame| {
                let payload = frame.payload;
                // A signal says these four things and no other.
                assert!(payload.keys().all(|key| {
                    ["resourceId", "contentChecksum", "outcome", "reason"].contains(&key.as_str())
                }));
                let text = |name: &str| {
                    payload[name]
                        .as_str()
                        .expect("a signal's member is text")
                        .to_owned()
                };
                (
                    text("resourceId"),
                    text("contentChecksum"),
                    text("outcome"),
                    payload
                        .get("reason")
                        .map(|reason| reason.as_str().expect("a reason is text").to_owned()),
                )
            })
            .collect()
    }
}

/// A decision as `smelt:settled` says it: the resource, the checksum of its
/// bytes, the outcome, and why, of one that was skipped.
pub type Signal = (String, String, String, Option<String>);

/// The signal that a resource was indexed from `data`.
pub fn indexed(resource: &str, data: &[u8]) -> Signal {
    (
        resource.to_owned(),
        checksum_of(data),
        "indexed".to_owned(),
        None,
    )
}

/// The signal that a resource whose bytes are `data` was skipped, and why.
pub fn skipped(resource: &str, data: &[u8], reason: &str) -> Signal {
    (
        resource.to_owned(),
        checksum_of(data),
        "skipped".to_owned(),
        Some(reason.to_owned()),
    )
}
