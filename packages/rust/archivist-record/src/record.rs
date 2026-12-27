//! The record as one thing: an append writes the line and changes the views,
//! and a rebuild makes the views what the log says.

use crate::ahead::{Found, ahead, found};
use crate::catalog::{Catalog, Gathering};
use crate::conversation::{self, Conversation, Step};
use crate::index::UriIndex;
use crate::log::{Appended, Events, Log, NotAppended};
use crate::names::Ways;
use crate::projections::Projections;
use crate::view::{self, Changing, Contents, Views};
use crate::{Object, RecordError};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use xynolog::channels::{
    Channel, FrameEntityTypeAdded, FrameTagSchemaAdded, YieldCloned, YieldCreated,
};
use xynolog::types::{ConversationId, ResourceId, RunId};
use xynolog_core::streams::{NoStream, Stated, StreamName};

pub struct Record {
    pub log: Log,
    pub views: Views,
    pub projections: Projections,
    pub index: UriIndex,
    /// Each conversation that has a turn, as its stream adds up to it. No file
    /// holds one but its stream.
    conversations: HashMap<ConversationId, Conversation>,
    /// Every resource that has a view, or none when that is not known: a list
    /// without one of them would say that it is not there.
    catalog: Option<Catalog>,
}

/// What of the log could not be read.
#[derive(Debug, Default)]
pub struct Unread {
    /// The streams that could not be, each with why: by its name, or by its
    /// directory where whose it is cannot be told.
    pub failed: Vec<(String, String)>,
    /// Lines and directories of the log that were passed over.
    pub notes: Vec<String>,
}

/// What a rebuild did.
#[derive(Debug, Default)]
pub struct Rebuilt {
    pub views: usize,
    pub reaped: Vec<PathBuf>,
    pub unread: Unread,
}

/// The stream `event` is in, by its type.
fn stream_of(event: &Object) -> Result<StreamName, NoStream> {
    let text = |member: &str| event.get(member).and_then(Value::as_str);
    let conversation = event
        .get("payload")
        .and_then(|payload| payload.get("conversationId"));
    StreamName::of(
        text("type").unwrap_or_default(),
        Stated {
            resource_id: text("resourceId"),
            user_id: text("userId"),
            conversation_id: conversation.and_then(Value::as_str),
        },
    )
}

/// What `event` says something of, where its stream holds events of more
/// things than one: an entity type, or a tag schema by its id.
fn subject(event: &Object) -> Option<&Value> {
    let payload = event.get("payload")?;
    match event.get("type")?.as_str()? {
        FrameEntityTypeAdded::NAME => payload.get("entityType"),
        FrameTagSchemaAdded::NAME => payload.get("schema")?.get("id"),
        _ => None,
    }
}

/// Each of `places`, as held by the resource `id`.
fn held_by(
    id: &ResourceId,
    places: BTreeSet<String>,
) -> impl Iterator<Item = (String, ResourceId)> {
    places.into_iter().map(|place| (place, id.clone()))
}

impl Record {
    /// The record of the working tree at `root`, with its views in
    /// `state_dir`.
    pub fn new(root: &Path, state_dir: &Path) -> Record {
        Record {
            log: Log::new(root),
            views: Views::new(state_dir),
            projections: Projections::new(state_dir),
            index: UriIndex::new(root, state_dir),
            conversations: HashMap::new(),
            catalog: None,
        }
    }

    /// Append `events`, which are of one stream. They are put on the disk, and
    /// then the views are changed.
    pub fn append(&mut self, events: Vec<Object>) -> Result<Appended, NotAppended> {
        let mut streams = Vec::with_capacity(events.len());
        for event in &events {
            streams.push(stream_of(event).map_err(RecordError::from)?);
        }
        streams.dedup();
        let stream = match streams.as_slice() {
            [] => return Ok(Appended::default()),
            [stream] => stream,
            _ => panic!("events of several streams are not appended together"),
        };
        // As it is before the append: afterwards the log says more. Where it cannot
        // be read the events are recorded all the same.
        let before = match stream {
            StreamName::Resource(id) => self.to_change(id, &events).map(Some),
            _ => Ok(None),
        };
        let appended = self.log.append(stream, events)?;
        match stream {
            StreamName::Resource(id) => {
                let mut changing = before?.expect("a resource's view was read");
                let before = changing.places();
                let held = changing.has_events();
                for event in &appended.events {
                    changing.apply(event);
                }
                let after = changing.places();
                let view = changing.changed();
                self.views.save(id, &view)?;
                if let Some(catalog) = &mut self.catalog {
                    catalog.put(id, &view, held);
                }
                self.index
                    .follow(id, &before, &after, &mut Ways::default())?;
            }
            StreamName::Conversation(id) => {
                let conversation = match self.conversations.remove(id) {
                    Some(mut held) => {
                        for event in &appended.events {
                            held.follow(event)?;
                        }
                        held
                    }
                    None => Conversation::of(self.log.events(stream)?)?,
                };
                self.conversations.insert(id.clone(), conversation);
            }
            StreamName::Vocabulary | StreamName::Principal(_) => {
                for event in &appended.events {
                    self.projections.apply(event)?;
                }
            }
        }
        Ok(appended)
    }

    /// Whether `event`, of the vocabulary or of a principal, says what its
    /// stream said last of the same thing: an entity type that is there, a
    /// tag schema equal to the one under its id, or the name a principal
    /// already has. It would change nothing.
    pub fn repeats(&mut self, event: &Object) -> Result<bool, RecordError> {
        self.log.ask_to_append(&stream_of(event)?, |recorded| {
            let mut repeats = false;
            for held in recorded {
                let held = held?;
                if held.get("type") == event.get("type") && subject(&held) == subject(event) {
                    repeats = held.get("payload") == event.get("payload");
                }
            }
            Ok(repeats)
        })
    }

    /// Whether the record holds the resource `id`: whether its log has an event.
    pub fn holds(&self, id: &str) -> Result<bool, RecordError> {
        let id = ResourceId::new(id).map_err(NoStream::from)?;
        Ok(self.log.last_sequence(&StreamName::Resource(id))? > 0)
    }

    /// Whether `events`, which are of one stream, are of a resource that the record
    /// does not hold and that they do not make.
    pub fn is_of_none_held(&self, events: &[Object]) -> Result<bool, RecordError> {
        let Some(first) = events.first() else {
            return Ok(false);
        };
        match (stream_of(first)?, first.get("type").and_then(Value::as_str)) {
            (StreamName::Resource(_), Some(YieldCreated::NAME | YieldCloned::NAME)) => Ok(false),
            (stream @ StreamName::Resource(_), _) => Ok(self.log.last_sequence(&stream)? == 0),
            _ => Ok(false),
        }
    }

    /// Every event of a resource, oldest first.
    pub fn resource_events(&self, resource_id: &str) -> Result<Events, RecordError> {
        let id = ResourceId::new(resource_id).map_err(NoStream::from)?;
        self.log.events(&StreamName::Resource(id))
    }

    /// What `ask` makes of every event of a resource, oldest first, for an
    /// append that hangs on them.
    pub fn ask_resource_to_append<T>(
        &mut self,
        resource_id: &str,
        ask: impl FnOnce(&mut Events) -> Result<T, RecordError>,
    ) -> Result<T, RecordError> {
        let id = ResourceId::new(resource_id).map_err(NoStream::from)?;
        self.log.ask_to_append(&StreamName::Resource(id), ask)
    }

    /// The conversation `id`: one with no turn, when it has no stream.
    pub fn conversation(&mut self, id: &ConversationId) -> Result<&Conversation, RecordError> {
        static NONE: LazyLock<Conversation> = LazyLock::new(Conversation::default);
        if !self.conversations.contains_key(id) {
            let stream = StreamName::Conversation(id.clone());
            let read = self
                .log
                .ask_to_append(&stream, |events| Conversation::of(events))?;
            if read == *NONE {
                return Ok(&NONE);
            }
            self.conversations.insert(id.clone(), read);
        }
        Ok(&self.conversations[id])
    }

    /// What the run `run_id` of the conversation `id` did, step by step.
    pub fn steps(&self, id: &ConversationId, run_id: &RunId) -> Result<Vec<Step>, RecordError> {
        let stream = StreamName::Conversation(id.clone());
        conversation::steps(self.log.events(&stream)?, run_id)
    }

    /// Every conversation that has a turn and can be read, in no order.
    pub fn conversations(&self) -> impl Iterator<Item = (&ConversationId, &Conversation)> {
        self.conversations.iter()
    }

    /// Read every conversation from its stream, as the process starts.
    pub fn read_conversations(&mut self) -> Result<Unread, RecordError> {
        let mut unread = Unread::default();
        self.conversations.clear();
        let mut streams = self.log.streams()?.names;
        streams.retain(|stream| matches!(stream, StreamName::Conversation(_)));
        let Record {
            log, conversations, ..
        } = self;
        let fetch = |stream: &StreamName| log.fetch(stream);
        ahead(&streams, fetch, |stream, fetched| {
            let read = fetched.and_then(|mut events| {
                let conversation = Conversation::of(&mut events);
                // A line that is no event is noted wherever it is.
                events.by_ref().for_each(drop);
                unread.notes.append(&mut events.unread);
                conversation
            });
            match (stream, read) {
                (StreamName::Conversation(id), Ok(conversation))
                    if !conversation.turns().is_empty() =>
                {
                    conversations.insert(id.clone(), conversation);
                }
                (_, Ok(_)) => {}
                (_, Err(error)) => unread.failed.push((stream.to_string(), error.to_string())),
            }
            Ok::<_, RecordError>(())
        })?;
        Ok(unread)
    }

    /// A resource's view: the one held, or else the one its events add up
    /// to. None for a resource with no events.
    pub fn view(&self, resource_id: &str) -> Result<Option<Object>, RecordError> {
        match self.views.get(resource_id)? {
            Some(view) => Ok(Some(view)),
            None => {
                let id = ResourceId::new(resource_id).map_err(NoStream::from)?;
                let mut events = self.resource_events(&id)?;
                let built = Record::built(&self.log, &id, &mut events)?;
                Ok(built.map(Changing::changed))
            }
        }
    }

    /// The view of the resource `id`, begun where it has none, to apply `events`
    /// to. Where they change its files the stream is read for the contents it had
    /// before: the view does not tell of their texts.
    fn to_change(&self, id: &ResourceId, events: &[Object]) -> Result<Changing, RecordError> {
        // Before the view, which is not held while the stream is read.
        let contents = match events.iter().any(view::changes_files) {
            true => Some(self.contents(id)?),
            false => None,
        };
        let Some(view) = self.views.get(id)? else {
            let built = Record::built(&self.log, id, &mut self.resource_events(id)?)?;
            return Ok(built.unwrap_or_else(|| Changing::begun(id)));
        };
        Ok(match contents {
            Some(contents) => Changing::with(view, contents),
            None => Changing::of(view),
        })
    }

    /// The contents the display of the resource `id` has had.
    fn contents(&self, id: &ResourceId) -> Result<Contents, RecordError> {
        let events = self.resource_events(id)?;
        let files = events.filter(|event| event.as_ref().map_or(true, view::changes_files));
        Ok(Contents::of(files.collect::<Result<_, _>>()?))
    }

    /// The view that `events`, those of the resource's stream from its first, add
    /// up to in sequence order: none where there are none. Each is let go once it
    /// is applied. Where one comes after a later one, as when two histories were
    /// joined by hand, all are read again and held, to be put in order.
    fn built(
        log: &Log,
        id: &ResourceId,
        events: &mut Events,
    ) -> Result<Option<Changing>, RecordError> {
        let mut view = Changing::begun(id);
        for event in events.by_ref() {
            let event = event?;
            if !view.is_in_order(&event) {
                *events = log.events(&StreamName::Resource(id.clone()))?;
                let all = events.collect::<Result<Vec<_>, _>>()?;
                return Ok(Changing::built(id, &all));
            }
            view.apply(&event);
        }
        Ok(view.has_events().then_some(view))
    }

    /// Every resource that has a view, as a list tells of it. The views are read
    /// for it only when it is not known: after a start without a rebuild, or when
    /// one of them could not be read before.
    pub fn catalog(&mut self) -> Result<&Catalog, RecordError> {
        let catalog = match self.catalog.take() {
            Some(catalog) => catalog,
            None => self.read_catalog()?,
        };
        Ok(self.catalog.insert(catalog))
    }

    /// Read every view, one at a time: together they can take more memory than
    /// there is.
    fn read_catalog(&self) -> Result<Catalog, RecordError> {
        let mut gathering = Gathering::default();
        for path in self.views.files()? {
            // The name of a resource's file is its id. Another file is nobody's.
            let id = path.file_stem().and_then(OsStr::to_str);
            if let Some(Ok(id)) = id.map(ResourceId::new)
                && self.views.path(&id)? == path
                && let Some(view) = self.view(&id)?
            {
                gathering.add(&id, &view);
            }
        }
        Ok(gathering.catalog())
    }

    /// Make a resource's view what `events` add up to, where `found` is what its
    /// file holds, add the places of its files to those `held`, and gather it for
    /// the catalog. Answers where its view is: with no events it has none. Where
    /// they cannot all be read, nothing is changed.
    fn rebuild_view(
        log: &Log,
        views: &Views,
        id: &ResourceId,
        events: &mut Events,
        found: Found,
        held: &mut BTreeMap<String, ResourceId>,
        gathering: &mut Gathering,
    ) -> Result<Option<PathBuf>, RecordError> {
        let Some(built) = Record::built(log, id, events)? else {
            return Ok(None);
        };
        let places = built.places();
        let view = built.changed();
        let path = views.save_if_changed(id, &view, found)?;
        held.extend(held_by(id, places));
        gathering.add(id, &view);
        Ok(Some(path))
    }

    /// Make the views and projections what the log says: replay the
    /// vocabulary's stream and every principal's, rebuild every resource's
    /// view and its index entries, and delete every view whose resource has
    /// no stream. A resource whose stream fails keeps its view, and the places
    /// it names that no other resource has. A conversation has no view.
    pub fn rebuild(&mut self) -> Result<Rebuilt, RecordError> {
        let mut rebuilt = Rebuilt::default();
        self.catalog = None;
        self.projections.clear()?;
        let streams = self.log.streams()?;
        rebuilt.unread.notes.extend(streams.notes);
        for (dir, error) in streams.unread {
            let dir = dir.display().to_string();
            rebuilt.unread.failed.push((dir, error.to_string()));
        }
        let mut known: HashSet<String> = HashSet::new();
        let mut read: HashSet<PathBuf> = HashSet::new();
        let mut held = BTreeMap::new();
        let mut held_by_failed = BTreeMap::new();
        let mut gathering = Gathering::default();
        let mut all_gathered = true;
        let Record {
            log,
            views,
            projections,
            ..
        } = self;
        let fetch = |stream: &StreamName| {
            let fetched = match stream {
                StreamName::Conversation(_) => Ok(Events::default()),
                _ => log.fetch(stream),
            };
            let view = match stream {
                // That of a stream that fails is not compared with anything.
                StreamName::Resource(id)
                    if fetched.as_ref().is_ok_and(|events| !events.are_cut_short()) =>
                {
                    views.path(id).ok()
                }
                _ => None,
            };
            (fetched, view.map_or(Found::Nothing, |path| found(&path)))
        };
        ahead(&streams.names, fetch, |stream, (fetched, view)| {
            let outcome = fetched.and_then(|mut events| {
                let outcome = match stream {
                    StreamName::Resource(id) => {
                        let (events, gathering) = (&mut events, &mut gathering);
                        Record::rebuild_view(log, views, id, events, view, &mut held, gathering)
                    }
                    StreamName::Vocabulary | StreamName::Principal(_) => {
                        // Read whole first: what half of a stream says may not be so.
                        let all = events.by_ref().collect::<Result<Vec<_>, _>>();
                        all.and_then(|all| {
                            all.iter().try_for_each(|event| projections.apply(event))
                        })
                        .map(|()| None)
                    }
                    StreamName::Conversation(_) => Ok(None),
                };
                rebuilt.unread.notes.append(&mut events.unread);
                outcome
            });
            let viewed = match outcome {
                Ok(view) => {
                    let viewed = view.is_some();
                    rebuilt.views += usize::from(viewed);
                    read.extend(view);
                    viewed
                }
                Err(error) => {
                    let failed = (stream.to_string(), error.to_string());
                    rebuilt.unread.failed.push(failed);
                    if let StreamName::Resource(id) = stream {
                        match views.get(id)? {
                            Some(view) => {
                                held_by_failed.extend(held_by(id, view::places(&view)));
                                gathering.add(id, &view);
                            }
                            None => all_gathered = false,
                        }
                        read.insert(views.path(id)?);
                    }
                    true
                }
            };
            if viewed && let StreamName::Resource(id) = stream {
                known.insert(id.to_string());
            }
            Ok::<_, RecordError>(())
        })?;

        for (place, id) in held_by_failed {
            held.entry(place).or_insert(id);
        }
        for (id, error) in self.index.rebuild(&held)? {
            let stream = StreamName::Resource(id).to_string();
            rebuilt.unread.failed.push((stream, error.to_string()));
        }

        self.catalog = all_gathered.then(|| gathering.catalog());

        let files = self.views.files().unwrap_or_else(|error| {
            xynolog_logging::error(
                "The views of resources with no stream were not deleted",
                json!({ "component": "archivist", "error": error.to_string() }),
            );
            Vec::new()
        });
        // What was just read is not read again: together, the views can take
        // more memory than there is.
        for path in files.into_iter().filter(|path| !read.contains(path)) {
            let view = view::read(&path);
            let of = view
                .as_ref()
                .and_then(|view| view.get("resource"))
                .and_then(|resource| resource.get("@id"))
                .and_then(Value::as_str);
            let kept = match of {
                Some(id) => known.contains(id),
                // A file that is not a view is not this pass's to judge.
                None => true,
            };
            if !kept && std::fs::remove_file(&path).is_ok() {
                rebuilt.reaped.push(path);
            }
        }
        Ok(rebuilt)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agents::a_text_made_by;
    use crate::ahead::{LARGEST_AHEAD, READ_AT_ONCE};
    use crate::traced::Seen;
    use xynolog::channels::{
        ConversationRunStarted, ConversationToolsCalled, JobAssigned, JobCancelAccepted,
        JobCancelled, JobCompleted, JobFailed, JobReleased, MarkAdded, MarkArchived,
        MarkBodyUpdated, MarkConversationNamed, MarkEntityTagAdded, MarkEntityTagRemoved,
        MarkRemoved, MarkUnarchived, PERSISTED_EVENT_TYPES, PrincipalProfiled, Recorded,
        YieldCloned, YieldCreated, YieldMoved, YieldRepresentationAdded,
        YieldRepresentationRemoved, YieldTurnAdded, YieldUpdated,
    };
    use xynolog::service_texts::archivist_layout_event_file_name;

    const ALICE: &str = "did:web:kb.example:users:alice%40kb.example";
    const BOB: &str = "did:web:kb.example:users:bob";
    const KB: &str = "did:web:kb.example";

    /// Where the storage-uri index is in the state directory.
    const INDEX: &str = "projections/storage-uri";

    /// A record of its own for a test, taken away with it.
    struct Kept {
        root: PathBuf,
        record: Record,
    }

    impl Kept {
        fn new() -> Kept {
            let root =
                std::env::temp_dir().join(format!("xynolog-record-{}", uuid::Uuid::new_v4()));
            let record = Record::new(&root, &root.join("state"));
            Kept { root, record }
        }

        fn append(&mut self, event: &Object) {
            self.record
                .append(vec![event.clone()])
                .expect("it is appended");
        }

        /// What a repeat of `event` is taken for.
        fn repeats(&mut self, event: &Object) -> bool {
            self.record.repeats(event).expect("its stream is read")
        }

        fn file(&self, stream: &str) -> PathBuf {
            let stream = stream.parse().expect("a stream's name");
            let first = archivist_layout_event_file_name(1);
            self.record.log.stream_dir(&stream).join(first)
        }

        /// The view in the file of the resource `id`.
        fn viewed(&self, id: &str) -> Object {
            let view = self.record.views.get(id).expect("an id");
            view.expect("a view is held")
        }

        /// The record as a start without a rebuild finds it.
        fn found(&self) -> Record {
            Record::new(&self.root, &self.root.join("state"))
        }

        /// Every resource as a rebuild elsewhere, from the log alone, lists it.
        fn listed_by_the_log(&self) -> Vec<Value> {
            let state = self.root.join("elsewhere");
            let mut record = Record::new(&self.root, &state);
            record.rebuild().expect("the views are rebuilt");
            std::fs::remove_dir_all(state).expect("the views are deleted");
            listed(&mut record)
        }

        /// The views and the index as a rebuild elsewhere makes them.
        fn made_by_the_log(&self) -> [Below; 2] {
            let state = self.root.join("elsewhere");
            let mut record = Record::new(&self.root, &state);
            record.rebuild().expect("the views are rebuilt");
            let made = ["resources", INDEX].map(|part| below(&state.join(part)));
            std::fs::remove_dir_all(state).expect("the views are deleted");
            made
        }

        fn rebuilt(&mut self) -> Rebuilt {
            self.record.rebuild().expect("the views are rebuilt")
        }

        fn projected(&self) -> Value {
            let projections = &self.record.projections;
            json!({
                "types": projections.entity_types().expect("read"),
                "schemas": projections.tag_schemas().expect("read"),
                "names": projections.profiles().expect("read")
                    .iter()
                    .map(|(did, profile)| json!([did, profile["name"]]))
                    .collect::<Vec<_>>(),
            })
        }
    }

    fn listed(record: &mut Record) -> Vec<Value> {
        record.catalog().expect("every view is read").all()
    }

    impl Drop for Kept {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    fn event(kind: &str, sender: &str, resource_id: Option<&str>, payload: Value) -> Object {
        let mut event = json!({ "type": kind, "userId": sender, "version": 1, "payload": payload });
        if let Some(resource_id) = resource_id {
            event["resourceId"] = json!(resource_id);
        }
        event.as_object().expect("an event is an object").clone()
    }

    fn entity_type(sender: &str, tag: &str) -> Object {
        let payload = json!({ "entityType": tag });
        event(FrameEntityTypeAdded::NAME, sender, None, payload)
    }

    fn tag_schema(schema: Value) -> Object {
        let payload = json!({ "schema": schema });
        event(FrameTagSchemaAdded::NAME, ALICE, None, payload)
    }

    fn named(who: &str, name: &str) -> Object {
        event(PrincipalProfiled::NAME, who, None, json!({ "name": name }))
    }

    fn created(id: &str) -> Object {
        event(
            YieldCreated::NAME,
            ALICE,
            Some(id),
            a_text_made_by(ALICE, id),
        )
    }

    /// A turn of `conversation`, whose message has its id.
    fn turn(conversation: &str, id: &str) -> Object {
        let message = json!({ "resourceId": id, "contentChecksum": "ab12" });
        let payload = json!({ "conversationId": conversation, "turnId": id, "message": message });
        event(YieldTurnAdded::NAME, ALICE, None, payload)
    }

    fn called(conversation: &str, name: &str) -> Object {
        let payload = json!({ "conversationId": conversation, "name": name });
        event(MarkConversationNamed::NAME, BOB, None, payload)
    }

    fn conversation(id: &str) -> ConversationId {
        ConversationId::new(id).expect("an id")
    }

    /// Each conversation the record holds, with the ids of its turns and what
    /// it is called.
    fn held(record: &Record) -> BTreeMap<String, (Vec<String>, Option<String>)> {
        record
            .conversations()
            .map(|(id, conversation)| {
                let turns = conversation.turns().iter();
                let turns = turns.map(|turn| turn.what.turn_id.to_string()).collect();
                (id.to_string(), (turns, conversation.name.clone()))
            })
            .collect()
    }

    /// What it answers of one it holds is what its log says, and another
    /// process reads the same there, with or without a rebuild.
    #[test]
    fn a_conversation_is_what_its_stream_says_before_a_restart_and_after_it() {
        let mut kept = Kept::new();
        for event in [
            turn("c-1", "t1"),
            turn("c-2", "t1"),
            turn("c-1", "t2"),
            called("c-1", "Sketches"),
        ] {
            kept.append(&event);
        }
        let turns = |ids: &[&str]| ids.iter().map(|&id| id.to_owned()).collect::<Vec<_>>();
        let expected = BTreeMap::from([
            (
                "c-1".to_owned(),
                (turns(&["t1", "t2"]), Some("Sketches".to_owned())),
            ),
            ("c-2".to_owned(), (turns(&["t1"]), None)),
        ]);
        assert_eq!(held(&kept.record), expected);

        let mut restarted = Record::new(&kept.root, &kept.root.join("state"));
        assert_eq!(held(&restarted), BTreeMap::new());
        let unread = restarted.read_conversations().expect("they are read");
        assert_eq!((unread.failed, unread.notes), (vec![], vec![]));
        assert_eq!(held(&restarted), expected);
        let rebuilt = restarted.rebuild().expect("the views are rebuilt");
        assert_eq!(rebuilt.views, 0);
        assert_eq!(rebuilt.unread.notes, Vec::<String>::new());
        assert_eq!(held(&restarted), expected);
    }

    /// One nobody has read yet is read when it is asked for or added to, and
    /// one that is not there is nothing, and is not kept.
    #[test]
    fn a_conversation_is_read_when_it_is_asked_for() {
        let mut kept = Kept::new();
        kept.append(&turn("c-1", "t1"));
        for asked_first in [false, true] {
            let mut record = Record::new(&kept.root, &kept.root.join("state"));
            if asked_first {
                let asked = record.conversation(&conversation("c-1")).expect("read");
                assert_eq!(asked.turns().len(), 2);
            }
            let next = if asked_first { "t3" } else { "t2" };
            record.append(vec![turn("c-1", next)]).expect("appended");
            let asked = record.conversation(&conversation("c-1")).expect("read");
            assert_eq!(asked.turns().len(), if asked_first { 3 } else { 2 });
            let none = record.conversation(&conversation("c-0")).expect("read");
            assert!(none.turns().is_empty());
            assert_eq!(record.conversations().count(), 1);
        }
    }

    #[test]
    fn a_conversation_whose_stream_does_not_add_up_is_left_out_and_said_to_be() {
        let mut kept = Kept::new();
        kept.append(&turn("c-1", "t1"));
        kept.append(&turn("c-2", "t1"));
        let file = kept.file("conversations/c-1");
        let line = std::fs::read_to_string(&file).expect("its file is read");
        std::fs::write(&file, format!("{line}{line}not an event\n")).expect("it is written");

        let unread = kept.record.read_conversations().expect("they are read");
        let [(stream, why)] = &unread.failed[..] else {
            panic!("one is not read: {:?}", unread.failed);
        };
        assert_eq!(stream, "conversations/c-1");
        assert!(why.contains("a turn has its id already"), "{why}");
        assert_eq!(unread.notes.len(), 1);
        assert_eq!(held(&kept.record).into_keys().collect::<Vec<_>>(), ["c-2"]);
        assert!(kept.record.conversation(&conversation("c-1")).is_err());
        let rebuilt = kept.rebuilt().unread;
        assert_eq!((rebuilt.failed, rebuilt.notes), (vec![], vec![]));
    }

    /// The disk takes nothing more of its stream, and the conversation is what
    /// it was.
    #[test]
    fn a_conversation_that_could_not_be_added_to_is_still_held() {
        let mut kept = Kept::new();
        kept.append(&turn("c-1", "t1"));
        let file = kept.file("conversations/c-1");
        let aside = file.with_extension("aside");
        std::fs::rename(&file, &aside).expect("its file is moved away");
        std::os::unix::fs::symlink("/dev/full", &file).expect("a full disk is there");
        let refused = kept.record.append(vec![turn("c-1", "t2")]);
        assert!(refused.is_err());
        std::fs::remove_file(&file).expect("the full disk is taken away");
        std::fs::rename(&aside, &file).expect("its file is put back");

        assert_eq!(held(&kept.record)["c-1"].0, ["t1"]);
        kept.append(&turn("c-1", "t2"));
        assert_eq!(held(&kept.record)["c-1"].0, ["t1", "t2"]);
    }

    #[test]
    fn a_runs_steps_are_read_from_its_conversations_stream() {
        let mut kept = Kept::new();
        kept.append(&turn("c-1", "t1"));
        let started = json!({
            "conversationId": "c-1", "runId": "r1", "answersTurnId": "t1",
            "given": [], "shownFromTurnId": "t1",
        });
        kept.append(&event(ConversationRunStarted::NAME, BOB, None, started));
        let calls = json!([{ "callId": "a", "tool": "browse", "arguments": { "n": 1 } }]);
        let called = json!({ "conversationId": "c-1", "runId": "r1", "calls": calls });
        kept.append(&event(ConversationToolsCalled::NAME, BOB, None, called));

        let run = RunId::new("r1").expect("an id");
        let steps = kept.record.steps(&conversation("c-1"), &run);
        let steps = steps.expect("its stream is read");
        assert_eq!(steps.len(), 1);
        assert_eq!(json!(steps[0].called.what.calls), calls);
        assert!(steps[0].results.is_empty());
    }

    #[test]
    fn each_event_is_filed_in_its_own_stream_and_a_rebuild_reads_them_all() {
        let mut kept = Kept::new();
        // Bob is named first, and is second by the bytes of the DIDs.
        for event in [
            entity_type(KB, "Person"),
            created("res-1"),
            named(BOB, "Bob"),
            named(ALICE, "Alice"),
            tag_schema(json!({ "id": "one" })),
            named(ALICE, "Alice A."),
            turn("c-1", "t1"),
        ] {
            kept.append(&event);
        }
        let alices = format!("principals/{ALICE}");
        let names = |kept: &Kept| -> BTreeSet<String> {
            let streams = kept.record.log.streams().expect("listed");
            assert_eq!((streams.notes.len(), streams.unread.len()), (0, 0));
            streams.names.iter().map(StreamName::to_string).collect()
        };
        assert_eq!(
            names(&kept),
            [
                "conversations/c-1",
                "resources/res-1",
                "vocabulary",
                &alices,
                &format!("principals/{BOB}")
            ]
            .map(str::to_owned)
            .into()
        );
        for (stream, events) in [("resources/res-1", 1), ("vocabulary", 2), (&alices, 2)] {
            let held = std::fs::read_to_string(kept.file(stream)).expect("its file is read");
            assert_eq!(held.lines().count(), events, "{stream}");
        }
        assert_eq!(kept.record.log.misplaced().expect("looked for"), None);

        let adds_up_to = json!({
            "types": ["Person"],
            "schemas": [{ "id": "one" }],
            "names": [[ALICE, "Alice A."], [BOB, "Bob"]],
        });
        assert_eq!(kept.projected(), adds_up_to);
        let rebuilt = kept.rebuilt();
        assert_eq!((rebuilt.views, rebuilt.unread.failed), (1, vec![]));
        assert_eq!(rebuilt.unread.notes, Vec::<String>::new());
        assert_eq!(kept.projected(), adds_up_to);
    }

    /// A file that is a link to itself cannot be read, whoever asks.
    #[test]
    fn a_stream_that_cannot_be_read_costs_a_rebuild_no_other() {
        let alices = format!("principals/{ALICE}");
        for (broken, number, left) in [
            (
                "vocabulary",
                json!({ "types": [], "schemas": [], "names": [[ALICE, "Alice"], [BOB, "Bob"]] }),
            ),
            (
                &alices,
                json!({ "types": ["Person"], "schemas": [], "names": [[BOB, "Bob"]] }),
            ),
        ]
        .into_iter()
        .flat_map(|(broken, left)| [(broken, 1, left.clone()), (broken, 2, left)])
        {
            let mut kept = Kept::new();
            for event in [
                entity_type(KB, "Person"),
                named(ALICE, "Alice"),
                named(BOB, "Bob"),
                created("res-1"),
            ] {
                kept.append(&event);
            }
            let first = kept.file(broken);
            let file = first.with_file_name(archivist_layout_event_file_name(number));
            if file == first {
                std::fs::remove_file(&file).expect("its file is taken away");
            }
            made_unreadable(&file);

            assert_eq!(kept.record.log.misplaced().expect("looked for"), None);
            let rebuilt = kept.rebuilt();
            assert_eq!(rebuilt.views, 1, "{broken}, {number}");
            let failed = rebuilt.unread.failed;
            assert_eq!(failed.len(), 1, "{broken}, {number}: {failed:?}");
            assert_eq!(kept.projected(), left, "{broken}, {number}");
        }
    }

    #[test]
    fn an_entity_type_repeats_when_the_vocabulary_holds_it_whoever_adds_it() {
        let mut kept = Kept::new();
        let person = entity_type(KB, "Person");
        assert!(!kept.repeats(&person));
        kept.append(&person);
        kept.append(&entity_type(ALICE, "Place"));
        let mut with_a_pencil = entity_type(ALICE, "Person");
        with_a_pencil.insert("instrument".into(), json!([{ "name": "A pencil" }]));
        assert!(kept.repeats(&person));
        assert!(kept.repeats(&with_a_pencil));
        for other in ["person", "Person ", "Pérson"] {
            assert!(!kept.repeats(&entity_type(KB, other)), "{other}");
        }
    }

    #[test]
    fn a_tag_schema_repeats_when_it_is_equal_to_the_last_under_its_id() {
        let mut kept = Kept::new();
        let read = |schema: &str| tag_schema(serde_json::from_str(schema).expect("JSON"));
        let first = read(r#"{"id":"a","name":"A","tags":[{"name":"x","examples":["1","2"]}]}"#);
        let turned = read(r#"{"tags":[{"examples":["1","2"],"name":"x"}],"name":"A","id":"a"}"#);
        let reordered = read(r#"{"id":"a","name":"A","tags":[{"name":"x","examples":["2","1"]}]}"#);
        assert!(!kept.repeats(&first));
        kept.append(&first);
        kept.append(&read(r#"{"id":"b","name":"A","tags":[]}"#));
        assert!(kept.repeats(&first));
        assert!(kept.repeats(&turned), "the order of members says nothing");
        assert!(!kept.repeats(&reordered), "the order of a list does");
        kept.append(&reordered);
        assert!(kept.repeats(&reordered));
        assert!(!kept.repeats(&first), "another has replaced it");
    }

    #[test]
    fn a_name_repeats_when_it_is_the_last_of_its_own_principal() {
        let mut kept = Kept::new();
        assert!(!kept.repeats(&named(ALICE, "Alice")));
        kept.append(&named(ALICE, "Alice"));
        assert!(kept.repeats(&named(ALICE, "Alice")));
        assert!(!kept.repeats(&named(BOB, "Alice")));
        kept.append(&named(ALICE, "Alice A."));
        assert!(!kept.repeats(&named(ALICE, "Alice")));
    }

    /// The file is put back with part of a line after its last, as a write that
    /// failed leaves it.
    #[test]
    fn an_event_after_one_whose_stream_could_not_be_read_is_on_a_line_of_its_own() {
        let mut kept = Kept::new();
        kept.append(&entity_type(KB, "Person"));
        let file = kept.file("vocabulary");
        let whole = std::fs::read_to_string(&file).expect("its file is read");
        std::fs::remove_file(&file).expect("its file is taken away");
        std::fs::create_dir(&file).expect("a directory is in its place");
        assert!(kept.record.repeats(&entity_type(KB, "Place")).is_err());
        std::fs::remove_dir(&file).expect("the directory is taken away");
        let cut = &whole[..whole.len() / 2];
        std::fs::write(&file, format!("{whole}{cut}")).expect("its file is put back");

        assert!(!kept.repeats(&entity_type(KB, "Place")));
        kept.append(&entity_type(KB, "Place"));
        let held = std::fs::read_to_string(&file).expect("its file is read");
        let lines: Vec<&str> = held.lines().collect();
        assert_eq!((lines.len(), lines[1]), (3, cut));
        assert_eq!(kept.projected()["types"], json!(["Person", "Place"]));
    }

    #[test]
    fn an_event_whose_stream_nobody_can_name_is_refused_and_writes_nothing() {
        let mut kept = Kept::new();
        for refused in [
            named(KB, "The knowledge base"),
            named("ada", "Ada"),
            event(YieldCreated::NAME, ALICE, None, json!({})),
            event(YieldCreated::NAME, ALICE, Some("../../res"), json!({})),
            event("no:such-event", ALICE, Some("res-1"), json!({})),
        ] {
            assert!(kept.record.append(vec![refused]).is_err());
        }
        assert!(!kept.root.exists());
    }

    /// One view held before, and one that is not there and is built first.
    #[test]
    fn a_view_takes_in_every_event_appended_together() {
        let mut kept = Kept::new();
        kept.append(&created("res-1"));
        let tagged = |entity_type: &str| {
            let payload = json!({ "entityType": entity_type });
            event(MarkEntityTagAdded::NAME, ALICE, Some("res-1"), payload)
        };
        for types in [["Person", "Place"], ["Date", "Author"]] {
            let record = &mut kept.record;
            record.append(types.map(tagged).to_vec()).expect("appended");
            let view = record.views.get("res-1").expect("read").expect("a view");
            let events = record.resource_events("res-1").expect("found");
            let events: Vec<_> = events.collect::<Result<_, _>>().expect("read");
            assert_eq!(Some(&view), view::build("res-1", &events).as_ref());
            assert_eq!(
                view["resource"]["entityTypes"].as_array().map(Vec::len),
                Some(events.len() - 1)
            );
            let state = kept.root.join("state");
            std::fs::remove_dir_all(state).expect("the views are deleted");
        }
    }

    /// The view held is as one written before now left it, with an empty list.
    #[test]
    fn a_rebuild_leaves_an_unlinked_annotation_no_body() {
        let mut kept = Kept::new();
        let link = json!({ "type": "SpecificResource", "source": "res-2", "purpose": "linking" });
        let annotation = json!({
            "id": "ann-1",
            "motivation": "linking",
            "target": { "source": "res-1" },
            "body": [link],
        });
        let unlinked = json!({
            "annotationId": "ann-1",
            "operations": [{ "op": "remove", "item": link }],
        });
        let added = json!({ "annotation": annotation });
        kept.append(&created("res-1"));
        kept.append(&event(MarkAdded::NAME, ALICE, Some("res-1"), added));
        kept.append(&event(
            MarkBodyUpdated::NAME,
            ALICE,
            Some("res-1"),
            unlinked,
        ));
        let mut old = kept.viewed("res-1");
        old["annotations"]["annotations"][0]["body"] = json!([]);
        kept.record
            .views
            .save("res-1", &old)
            .expect("it is written");

        kept.rebuilt();
        let annotation = &kept.viewed("res-1")["annotations"]["annotations"][0];
        assert_eq!(annotation["id"], json!("ann-1"));
        assert_eq!(annotation.get("body"), None);
    }

    /// Put a link to itself where `path` is: nobody can read or list it.
    fn made_unreadable(path: &Path) {
        std::os::unix::fs::symlink(path, path).expect("a link to itself is made");
    }

    #[test]
    fn a_view_that_cannot_be_read_is_built_from_the_log_and_written_again() {
        let mut kept = Kept::new();
        kept.append(&created("res-1"));
        let whole = kept.viewed("res-1");
        let path = kept.record.views.path("res-1").expect("a path");
        std::fs::remove_file(&path).expect("the view is taken away");
        made_unreadable(&path);

        let read = kept.record.view("res-1").expect("the log is read");
        assert_eq!(read.as_ref(), Some(&whole));
        assert_eq!(listed(&mut kept.found()), kept.listed_by_the_log());

        let payload = json!({ "entityType": "Person" });
        kept.append(&event(
            MarkEntityTagAdded::NAME,
            ALICE,
            Some("res-1"),
            payload,
        ));
        let events = kept.record.resource_events("res-1").expect("found");
        let events: Vec<_> = events.collect::<Result<_, _>>().expect("read");
        assert_eq!(Some(kept.viewed("res-1")), view::build("res-1", &events));
    }

    /// Only one shard of them cannot be: which views it holds is not known.
    #[test]
    fn views_that_cannot_be_listed_are_a_failure_and_delete_nothing() {
        let mut kept = Kept::new();
        kept.append(&created("res-1"));
        let views = &kept.record.views;
        let mut of_nobody = kept.viewed("res-1");
        of_nobody["resource"]["@id"] = json!("res-2");
        views
            .save("res-2", &of_nobody)
            .expect("a view with no stream is written");
        let path = views.path("res-2").expect("a path");
        let shard = kept.root.join("state/resources/a-shard");
        made_unreadable(&shard);

        let mut found = kept.found();
        for _ in 0..2 {
            assert!(found.catalog().is_err());
        }
        let rebuilt = kept.rebuilt();
        assert_eq!((rebuilt.views, rebuilt.reaped.len()), (1, 0));
        assert!(path.exists());
        assert_eq!(listed(&mut kept.record), kept.listed_by_the_log());

        std::fs::remove_file(&shard).expect("the link is removed");
        assert_eq!(listed(&mut found).len(), 2);
        assert_eq!(kept.rebuilt().reaped, [path]);
    }

    /// An event of `C` in the stream of `res-1`, whose payload is held to the type
    /// `C` gives it.
    fn of<C: Recorded>(payload: Value) -> Object {
        serde_json::from_value::<C::Event>(payload.clone()).expect("the payload is its event's");
        event(C::NAME, ALICE, Some("res-1"), payload)
    }

    /// An event of each kind a resource's stream has, some twice, so that each has
    /// something to change.
    fn of_every_kind() -> Vec<Object> {
        let annotation = |id: &str| {
            json!({
                "@context": "http://www.w3.org/ns/anno.jsonld",
                "type": "Annotation",
                "id": id,
                "motivation": "tagging",
                "target": { "source": "res-1" },
                "created": "2026-01-01T00:00:00.000Z",
            })
        };
        let mut message = a_text_made_by(ALICE, "One");
        message["madeAs"] = json!("message");
        let mut cloned = a_text_made_by(ALICE, "A copy");
        cloned["parentResourceId"] = json!("res-2");
        cloned["entityTypes"] = json!(["Letter"]);
        let picture = json!({
            "mediaType": "image/png",
            "checksum": "cd34",
            "rel": "source",
            "storageUri": "file://a.png",
        });
        let tag = json!({ "type": "TextualBody", "value": "Person", "purpose": "tagging" });
        let job = |more: Value| {
            let mut payload =
                json!({ "jobId": "job-1", "jobType": "mark", "attempt": 1, "holder": BOB });
            for (name, value) in more.as_object().expect("an object") {
                payload[name] = value.clone();
            }
            payload
        };
        vec![
            of::<YieldCreated>(message),
            of::<YieldCloned>(cloned),
            of::<YieldUpdated>(json!({ "contentChecksum": "ab12", "contentByteSize": 7 })),
            of::<YieldRepresentationAdded>(json!({ "representation": picture })),
            of::<YieldMoved>(json!({ "fromUri": "file://a.png", "toUri": "file://b.png" })),
            of::<YieldRepresentationRemoved>(json!({ "checksum": "cd34" })),
            of::<MarkEntityTagAdded>(json!({ "entityType": "Person" })),
            of::<MarkEntityTagAdded>(json!({ "entityType": "Place" })),
            of::<MarkEntityTagRemoved>(json!({ "entityType": "Person" })),
            of::<MarkAdded>(json!({ "annotation": annotation("ann-1") })),
            of::<MarkAdded>(json!({ "annotation": annotation("ann-2") })),
            of::<MarkBodyUpdated>(json!({
                "annotationId": "ann-1",
                "operations": [{ "op": "add", "item": tag }],
            })),
            of::<MarkRemoved>(json!({ "annotationId": "ann-1" })),
            of::<MarkArchived>(json!({})),
            of::<MarkUnarchived>(json!({})),
            of::<JobAssigned>(job(json!({ "requester": ALICE }))),
            of::<JobCancelAccepted>(job(json!({ "cancelRequestedBy": ALICE }))),
            of::<JobReleased>(job(json!({}))),
            of::<JobFailed>(job(json!({ "error": "it was tired", "willRetry": true }))),
            of::<JobCancelled>(job(
                json!({ "requester": ALICE, "cancelRequestedBy": ALICE }),
            )),
            of::<JobCompleted>(job(json!({}))),
        ]
    }

    /// Before a restart, after one without a rebuild, and after one with it.
    #[test]
    fn the_catalog_is_what_the_log_says_after_every_kind_of_event() {
        let kinds: BTreeSet<String> = of_every_kind()
            .iter()
            .map(|event| event["type"].as_str().expect("a type").to_owned())
            .collect();
        let of_a_resource = |kind: &&&str| {
            let stated = Stated {
                resource_id: Some("res-1"),
                user_id: Some(ALICE),
                conversation_id: Some("c"),
            };
            let stream = StreamName::of(kind, stated);
            matches!(stream, Ok(StreamName::Resource(_)))
        };
        let recorded = PERSISTED_EVENT_TYPES.iter().filter(of_a_resource);
        assert_eq!(kinds, recorded.map(|&kind| kind.to_owned()).collect());

        let mut kept = Kept::new();
        kept.append(&created("res-0"));
        let mut before = listed(&mut kept.record);
        for event in of_every_kind() {
            kept.append(&event);
            let expected = kept.listed_by_the_log();
            let kind = event["type"].as_str().expect("a type");
            assert_eq!(listed(&mut kept.record), expected, "{kind}");
            assert_eq!(listed(&mut kept.found()), expected, "{kind}: started again");
            // No list tells of a job, nor of what an annotation says.
            let untold = kind.starts_with("job:") || kind == MarkBodyUpdated::NAME;
            assert_eq!(expected == before, untold, "{kind}");
            before = expected;
        }
        kept.rebuilt();
        assert_eq!(listed(&mut kept.record), before);
    }

    /// A text at `shared.txt`, which has a picture at a place of its own.
    fn two_files(id: &str) -> [Object; 2] {
        let picture = json!({
            "mediaType": "image/png",
            "checksum": "cd34",
            "rel": "source",
            "storageUri": format!("file://{id}.png"),
        });
        let added = json!({ "representation": picture });
        [
            created_at(id, "shared.txt"),
            event(YieldRepresentationAdded::NAME, ALICE, Some(id), added),
        ]
    }

    /// Each is the one that fails, so that it is read first once and last once.
    #[test]
    fn a_resource_whose_stream_cannot_be_read_keeps_the_places_no_other_has() {
        for (failing, other) in [("res-1", "res-2"), ("res-2", "res-1")] {
            let mut kept = Kept::new();
            for id in ["res-1", "res-2"] {
                two_files(id).iter().for_each(|event| kept.append(event));
            }
            let holder = |kept: &Kept, file: &str| {
                let holder = kept.record.index.resolve(&format!("file://{file}"));
                holder.expect("the index is read")
            };
            let (own, others) = (format!("{failing}.png"), format!("{other}.png"));
            let stream = kept.file(&format!("resources/{failing}"));
            let aside = kept.root.join("aside");
            std::fs::rename(&stream, &aside).expect("the log's file is put aside");
            made_unreadable(&stream);
            for _ in 0..2 {
                assert_eq!(kept.rebuilt().unread.failed.len(), 1);
                assert_eq!(holder(&kept, "shared.txt").as_deref(), Some(other));
                assert_eq!(holder(&kept, &own).as_deref(), Some(failing));
                assert_eq!(holder(&kept, &others).as_deref(), Some(other));
            }

            // A view that cannot be read names no place.
            let view = kept.record.views.path(failing).expect("a path");
            std::fs::remove_file(&view).expect("the view is taken away");
            made_unreadable(&view);
            kept.rebuilt();
            assert_eq!(holder(&kept, &own), None);
            assert_eq!(holder(&kept, "shared.txt").as_deref(), Some(other));

            std::fs::remove_file(&stream).expect("the link is removed");
            std::fs::rename(&aside, &stream).expect("the log's file is put back");
            assert_eq!(kept.rebuilt().unread.failed.len(), 0);
            let state = kept.root.join("state");
            let made = ["resources", INDEX].map(|part| below(&state.join(part)));
            assert!(made == kept.made_by_the_log(), "{failing}: {made:?}");
        }
    }

    /// Many more resources than are read at once. Some have a line that is no event,
    /// some cannot be read, one is too large to be read ahead, and the first and
    /// the last have a file at one place.
    #[test]
    fn a_rebuild_ends_as_one_that_reads_a_stream_after_the_other() {
        let mut kept = Kept::new();
        for number in 0..96 {
            let id = format!("res-{number}");
            kept.append(&created_at(&id, &format!("{number}.txt")));
            let file = kept.file(&format!("resources/{id}"));
            if number % 5 == 0 {
                let held = std::fs::read_to_string(&file).expect("it is read");
                std::fs::write(&file, held + "no event\n").expect("it is written");
            }
        }
        let streams = kept.record.log.streams().expect("they are found").names;
        let ids: Vec<String> = streams
            .iter()
            .filter_map(|stream| match stream {
                StreamName::Resource(id) => Some(id.to_string()),
                _ => None,
            })
            .collect();
        let (first, last) = (&ids[0], &ids[ids.len() - 1]);
        for id in [first, last] {
            let picture = json!({ "mediaType": "image/png", "checksum": "cd34", "rel": "source", "storageUri": "file://shared.png" });
            let added = json!({ "representation": picture });
            kept.append(&event(
                YieldRepresentationAdded::NAME,
                ALICE,
                Some(id),
                added,
            ));
        }
        let large = &ids[ids.len() / 2];
        let long = "x".repeat(LARGEST_AHEAD as usize);
        let annotation = json!({ "id": "ann-1", "motivation": "commenting", "body": [{ "type": "TextualBody", "value": long }] });
        let added = json!({ "annotation": annotation });
        kept.append(&event(MarkAdded::NAME, ALICE, Some(large), added));
        for id in ids.iter().skip(1).step_by(7) {
            let file = kept.file(&format!("resources/{id}"));
            std::fs::remove_file(&file).expect("the log's file is taken away");
            made_unreadable(&file);
        }

        let (mut notes, mut failed, mut views) = (Vec::new(), Vec::new(), 0);
        for stream in &streams {
            let mut events = kept.record.log.events(stream).expect("it is found");
            match events.by_ref().collect::<Result<Vec<_>, _>>() {
                Ok(_) => views += usize::from(matches!(stream, StreamName::Resource(_))),
                Err(error) => failed.push((stream.to_string(), error.to_string())),
            }
            notes.append(&mut events.unread);
        }
        assert!(notes.len() > 5 && failed.len() > 5, "{notes:?} {failed:?}");
        let large_view = kept.record.views.path(large).expect("a path");
        for _ in 0..3 {
            let held = std::fs::read_to_string(&large_view).expect("it is read");
            let other = held.replacen("xxx", "xyx", 1);
            assert_ne!(other, held);
            std::fs::write(&large_view, other).expect("it is written");
            let rebuilt = kept.rebuilt();
            assert_eq!(rebuilt.unread.notes, notes);
            assert_eq!(rebuilt.unread.failed, failed);
            assert_eq!(rebuilt.views, views);
            let holder = kept.record.index.resolve("file://shared.png");
            assert_eq!(holder.expect("the index is read").as_ref(), Some(last));
            let view = kept.viewed(large);
            let said = view["annotations"].to_string();
            assert!(said.contains(&long), "{large}");
        }
    }

    /// An event of `res-1` that adds an annotation whose text is of `length`.
    fn annotated(id: &str, length: usize) -> Object {
        let body = [json!({ "type": "TextualBody", "value": "x".repeat(length) })];
        let annotation = json!({ "id": id, "motivation": "commenting", "body": body });
        let added = json!({ "annotation": annotation });
        event(MarkAdded::NAME, ALICE, Some("res-1"), added)
    }

    /// Read ahead and not: what comes before what cannot be read is in no view.
    #[test]
    fn a_history_that_cannot_be_read_to_its_end_leaves_the_view_as_it_was() {
        for length in [1, LARGEST_AHEAD as usize] {
            let mut kept = Kept::new();
            kept.append(&created("res-1"));
            let first = kept.file("resources/res-1");
            let path = kept.record.views.path("res-1").expect("a path");
            let before = std::fs::read(&path).expect("the view is read");
            let listed_before = listed(&mut kept.record);
            kept.append(&annotated("ann-1", length));
            let whole = std::fs::read(&path).expect("the view is read");
            std::fs::write(&path, &before).expect("the view is as it was");
            let held = std::fs::read_to_string(&first).expect("its file is read");
            std::fs::write(&first, format!("{held}no event\n")).expect("it is written");
            let next = first.with_file_name(archivist_layout_event_file_name(2));
            made_unreadable(&next);

            let rebuilt = kept.rebuilt();
            assert_eq!(rebuilt.views, 0);
            let [(stream, why)] = &rebuilt.unread.failed[..] else {
                panic!("one is not read: {:?}", rebuilt.unread.failed);
            };
            assert_eq!(stream, "resources/res-1");
            assert!(why.contains(&next.display().to_string()), "{why}");
            assert_eq!(rebuilt.unread.notes.len(), 1);
            assert_eq!(std::fs::read(&path).expect("it is read"), before);
            assert_eq!(listed(&mut kept.record), listed_before);

            std::fs::remove_file(&next).expect("the link is taken away");
            assert_eq!(kept.rebuilt().views, 1);
            assert_eq!(std::fs::read(&path).expect("it is read"), whole);
        }
    }

    /// As two histories that were joined by hand are.
    #[test]
    fn a_history_that_is_out_of_order_adds_up_to_what_it_does_in_order() {
        let mut kept = Kept::new();
        for event in [
            created("res-1"),
            annotated("ann-1", 1),
            annotated("ann-2", 1),
            annotated("ann-3", 1),
        ] {
            kept.append(&event);
        }
        let whole = kept.viewed("res-1");
        let file = kept.file("resources/res-1");
        let held = std::fs::read_to_string(&file).expect("its file is read");
        let lines: Vec<&str> = held.lines().collect();
        let joined = [lines[0], "no event", lines[3], lines[1], lines[2]].join("\n");
        std::fs::write(&file, joined + "\n").expect("its file is written");

        for name in ["ann-1", "ann-2", "ann-3"] {
            assert!(whole["annotations"].to_string().contains(name), "{name}");
        }
        let path = kept.record.views.path("res-1").expect("a path");
        std::fs::remove_file(&path).expect("the view is taken away");
        let asked = kept.record.view("res-1").expect("the log is read");
        assert_eq!(asked.as_ref(), Some(&whole));
        let rebuilt = kept.rebuilt();
        assert_eq!((rebuilt.views, rebuilt.unread.notes.len()), (1, 1));
        assert_eq!(kept.viewed("res-1"), whole);
    }

    #[test]
    fn an_event_is_recorded_though_neither_the_view_nor_the_history_can_be_read() {
        let mut kept = Kept::new();
        kept.append(&created("res-1"));
        let first = kept.file("resources/res-1");
        let next = first.with_file_name(archivist_layout_event_file_name(2));
        std::fs::rename(&first, &next).expect("its file is the second");
        made_unreadable(&first);
        let path = kept.record.views.path("res-1").expect("a path");
        std::fs::remove_file(&path).expect("the view is taken away");

        let mut record = kept.found();
        let refused = record.append(vec![annotated("ann-1", 1)]);
        assert!(
            matches!(refused, Err(NotAppended::Refused(_))),
            "{refused:?}"
        );
        let recorded = std::fs::read_to_string(&next).expect("its file is read");
        assert_eq!(recorded.lines().count(), 2);
        assert!(!path.exists());
    }

    /// A copy of a view beside the views is no second resource.
    #[test]
    fn a_view_in_a_file_that_is_not_its_resources_is_in_no_list() {
        let mut kept = Kept::new();
        kept.append(&created("res-1"));
        let view = crate::indented(&kept.viewed("res-1"));
        for name in ["res-1.json", "res-2.json", "not an id.json"] {
            let beside = kept.root.join("state/resources").join(name);
            std::fs::write(beside, &view).expect("it is written");
        }
        assert_eq!(listed(&mut kept.found()), kept.listed_by_the_log());
        kept.rebuilt();
        assert_eq!(listed(&mut kept.record), kept.listed_by_the_log());
    }

    /// One whose view cannot be read either cannot be told, and is not left out.
    #[test]
    fn a_resource_whose_stream_cannot_be_read_is_listed_as_its_view_has_it() {
        let mut kept = Kept::new();
        kept.append(&created("res-1"));
        kept.append(&created("res-2"));
        let expected = listed(&mut kept.record);
        let (stream, view) = (
            kept.file("resources/res-1"),
            kept.record.views.path("res-1"),
        );
        let (view, aside) = (view.expect("a path"), kept.root.join("aside"));
        std::fs::rename(&stream, &aside).expect("the log's file is put aside");
        made_unreadable(&stream);
        assert_eq!(kept.rebuilt().unread.failed.len(), 1);
        assert_eq!(listed(&mut kept.record), expected);

        std::fs::remove_file(&view).expect("the view is taken away");
        made_unreadable(&view);
        assert_eq!(kept.rebuilt().unread.failed.len(), 1);
        let why = kept.record.catalog().err().expect("it is not known");
        assert!(why.to_string().contains("res-1"), "{why}");
        kept.append(&created("res-3"));
        assert!(kept.record.catalog().is_err());

        std::fs::remove_file(&stream).expect("the link is removed");
        std::fs::rename(&aside, &stream).expect("the log's file is put back");
        assert_eq!(listed(&mut kept.record), kept.listed_by_the_log());
    }

    /// A text whose file is at `place` in the working tree.
    fn created_at(id: &str, place: &str) -> Object {
        let mut event = created(id);
        event["payload"]["storageUri"] = json!(format!("file://{place}"));
        event
    }

    type Below = BTreeMap<PathBuf, Option<Vec<u8>>>;

    /// Everything below `dir`: each file with its bytes, each link as one, and
    /// each directory.
    fn below(dir: &Path) -> Below {
        let mut found = BTreeMap::new();
        let mut pending = vec![dir.to_path_buf()];
        while let Some(at) = pending.pop() {
            for entry in std::fs::read_dir(&at).expect("it is listed") {
                let path = entry.expect("it is listed").path();
                let kind = std::fs::symlink_metadata(&path).expect("it is there");
                let name = path.strip_prefix(dir).expect("it is below").to_path_buf();
                let held = if kind.is_dir() {
                    None
                } else if kind.is_symlink() {
                    Some(b"a link".to_vec())
                } else {
                    Some(std::fs::read(&path).expect("it is read"))
                };
                if held.is_none() {
                    pending.push(path);
                }
                found.insert(name, held);
            }
        }
        found
    }

    #[test]
    fn a_rebuild_puts_right_every_view_and_index_entry_that_is_not_what_the_log_says() {
        let mut kept = Kept::new();
        kept.append(&created_at("res-1", "one.txt"));
        kept.append(&created_at("res-2", "two.txt"));
        let state = kept.root.join("state");
        let expected = kept.made_by_the_log();
        let catalog = kept.listed_by_the_log();
        let view = kept.record.views.path("res-1").expect("a path");
        let entry_of = |place: &str| {
            let entries = below(&state.join(INDEX));
            let holds = |held: &Vec<u8>| String::from_utf8_lossy(held).contains(place);
            let (path, _) = entries
                .iter()
                .find(|(_, held)| held.as_ref().is_some_and(holds))
                .expect("the place has an entry");
            state.join(INDEX).join(path)
        };
        let (entry, other) = (entry_of("one.txt"), entry_of("two.txt"));
        let shard = entry.parent().expect("a shard").to_path_buf();
        let stray = state.join(INDEX).join("ff/ff/of-no-place.json");

        type Damage<'a> = (&'a str, &'a Path, fn(&Path));
        let changed: fn(&Path) = |path| {
            let held = std::fs::read_to_string(path).expect("read");
            std::fs::write(path, held.replace("res-1", "res-9")).expect("written");
        };
        let spaced: fn(&Path) = |path| {
            let held = std::fs::read_to_string(path).expect("read");
            std::fs::write(path, held + "\n").expect("written");
        };
        let cut: fn(&Path) = |path| {
            let held = std::fs::read(path).expect("read");
            std::fs::write(path, &held[..held.len() / 2]).expect("written");
        };
        let gone: fn(&Path) = |path| std::fs::remove_file(path).expect("removed");
        let linked: fn(&Path) = |path| {
            std::fs::remove_file(path).expect("removed");
            made_unreadable(path);
        };
        // A link that leads to what the file is to say is no file that says it.
        let moved: fn(&Path) = |path| {
            let state = path.ancestors().find(|above| above.ends_with("state"));
            let elsewhere = state.expect("it is in it").with_file_name("elsewhere");
            std::fs::rename(path, &elsewhere).expect("renamed");
            std::os::unix::fs::symlink(&elsewhere, path).expect("a link is made");
        };
        let a_directory: fn(&Path) = |path| {
            std::fs::remove_file(path).expect("removed");
            std::fs::create_dir_all(path.join("within")).expect("made");
            std::fs::write(path.join("within/a.json"), "{}").expect("written");
        };
        let a_file: fn(&Path) = |path| {
            std::fs::remove_dir_all(path).expect("removed");
            std::fs::write(path, "{}").expect("written");
        };
        let added: fn(&Path) = |path| {
            std::fs::create_dir_all(path.parent().expect("a directory")).expect("made");
            std::fs::write(path, "{}").expect("written");
        };
        let index = state.join(INDEX);
        let a_link: fn(&Path) = |path| {
            std::fs::remove_dir_all(path).expect("removed");
            made_unreadable(path);
        };
        let damages: [Damage; 16] = [
            ("nothing", &view, |_| {}),
            ("a view changed", &view, changed),
            ("a view with a line more", &view, spaced),
            ("a view cut short", &view, cut),
            ("a view gone", &view, gone),
            ("a view nobody can read", &view, linked),
            ("a view that is a link", &view, moved),
            ("an entry changed", &entry, changed),
            ("an entry with a line more", &entry, spaced),
            ("an entry cut short", &entry, cut),
            ("an entry nobody can read", &other, linked),
            ("an entry that is a link", &entry, moved),
            ("a directory in an entry's place", &entry, a_directory),
            ("a file in a shard's place", &shard, a_file),
            ("an entry of no place", &stray, added),
            ("a link in the index's place", &index, a_link),
        ];
        for (damage, path, done) in damages {
            done(path);
            let rebuilt = kept.rebuilt();
            assert_eq!(
                (rebuilt.views, rebuilt.unread.failed.len()),
                (2, 0),
                "{damage}"
            );
            let found = [below(&state.join("resources")), below(&state.join(INDEX))];
            assert!(found == expected, "{damage}: {found:?}");
            assert_eq!(listed(&mut kept.record), catalog, "{damage}");
        }
    }

    /// A record of texts whose places have their entries in more of the index's
    /// first shards than are swept at once, and in each of the shards there can
    /// be a file that is no place's entry, two of its directories down. These
    /// files too.
    fn with_entries_of_no_place() -> (Kept, Vec<PathBuf>) {
        let mut kept = Kept::new();
        for text in 0..4 * READ_AT_ONCE {
            kept.append(&created_at(&format!("res-{text}"), &format!("{text}.txt")));
        }
        let index = kept.root.join("state").join(INDEX);
        let shards = std::fs::read_dir(&index).expect("the index is listed");
        assert!(shards.count() > 2 * READ_AT_ONCE);
        let strays: Vec<PathBuf> = (0..=0xff)
            .map(|first| index.join(format!("{first:02x}/of/no-place.json")))
            .collect();
        for stray in &strays {
            std::fs::create_dir_all(stray.parent().expect("a directory")).expect("made");
            std::fs::write(stray, "{}").expect("written");
        }
        (kept, strays)
    }

    #[test]
    fn a_rebuild_leaves_nothing_in_any_shard_of_the_index_but_the_places_entries() {
        let (mut kept, _) = with_entries_of_no_place();
        let expected = kept.made_by_the_log();
        assert_eq!(kept.rebuilt().views, 4 * READ_AT_ONCE);
        let state = kept.root.join("state");
        assert!([below(&state.join("resources")), below(&state.join(INDEX))] == expected);
    }

    #[test]
    fn a_rebuild_that_cannot_delete_from_the_index_says_what_and_every_places_entry_stays() {
        let test = "record::tests::a_rebuild_that_cannot_delete_from_the_index_says_what_and_every_places_entry_stays";
        let (mut kept, strays) = with_entries_of_no_place();
        let one = strays[0x99].to_str().expect("a path of letters");
        let failing = [
            "strace",
            "-f",
            "-qq",
            "-o",
            "/dev/null",
            "-P",
            one,
            "-e",
            "trace=/^unlink",
            "-e",
            "inject=/^unlink:error=EIO",
        ];
        let Some(ran) = crate::traced::again(test, &failing, &kept.root) else {
            let root = std::env::temp_dir();
            let rebuilt = Record::new(&root, &root.join("state")).rebuild();
            println!("{}", rebuilt.map(drop).expect_err("one is not deleted"));
            return;
        };
        let printed = String::from_utf8_lossy(&ran.stdout);
        assert!(ran.status.success(), "{printed}");
        assert!(
            printed.contains(&format!("cannot remove {one}")),
            "{printed}"
        );
        let [_, entries] = kept.made_by_the_log();
        let left = below(&kept.root.join("state").join(INDEX));
        assert!(
            entries
                .iter()
                .all(|(path, held)| left.get(path) == Some(held))
        );

        kept.rebuilt();
        assert!(below(&kept.root.join("state").join(INDEX)) == entries);
    }

    /// What it makes and what it knows are the same as after the first.
    #[test]
    fn a_rebuild_writes_no_view_and_no_index_entry_that_has_not_changed() {
        let test =
            "record::tests::a_rebuild_writes_no_view_and_no_index_entry_that_has_not_changed";
        let at = std::env::temp_dir().join(format!("xynolog-record-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&at).expect("a directory for the other process");
        let Some(seen) = crate::traced::seen(test, &at) else {
            let mut kept = Kept::new();
            kept.append(&created_at("res-1", "one.txt"));
            kept.append(&created_at("res-2", "two.txt"));
            kept.rebuilt();
            let key = Ways::default()
                .place(&kept.root.join("one.txt"))
                .key()
                .to_owned();
            assert_eq!(kept.record.index.alike(&key), ["file://one.txt"]);

            kept.append(&created_at("res-3", "three.txt"));
            let changed = kept.record.views.path("res-1").expect("a path");
            std::fs::write(&changed, "{}").expect("it is written");
            crate::traced::say("again");
            assert_eq!(kept.rebuilt().views, 3);
            crate::traced::say("done");
            assert_eq!(kept.record.index.alike(&key), ["file://one.txt"]);
            return;
        };
        std::fs::remove_dir_all(&at).expect("the directory is removed");
        let said = |what: &str| {
            let said = Seen::Said(what.to_owned());
            seen.iter()
                .position(|seen| *seen == said)
                .expect("it is said")
        };
        let named: Vec<_> = seen[said("again")..said("done")]
            .iter()
            .filter_map(|seen| match seen {
                Seen::Call(call, path) if call == "rename" => Some(path.as_str()),
                _ => None,
            })
            .filter(|path| path.contains("/state/resources/") || path.contains(INDEX))
            .filter_map(|path| path.rsplit('/').next())
            .collect();
        assert_eq!(named, ["res-1.json"]);
    }

    /// The view it makes, to see whether it has changed, and each other file, to
    /// see whose view it holds.
    #[test]
    fn a_rebuild_reads_no_view_twice() {
        let test = "record::tests::a_rebuild_reads_no_view_twice";
        let at = std::env::temp_dir().join(format!("xynolog-record-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&at).expect("a directory for the other process");
        let trace = at.join("trace");
        let watching = [
            "strace",
            "-f",
            "-qq",
            "-s",
            "4096",
            "-e",
            "trace=write,/^open",
            "-o",
            trace.to_str().expect("a path of letters"),
        ];
        let Some(ran) = crate::traced::again(test, &watching, &at) else {
            let mut kept = Kept::new();
            for id in ["written", "failing"] {
                kept.append(&created(id));
            }
            let failing = kept.file("resources/failing");
            std::fs::remove_file(&failing).expect("the log's file is taken away");
            made_unreadable(&failing);
            let views = kept.root.join("state/resources");
            let mut left_over = kept.viewed("written");
            let elsewhere = views.join("elsewhere.json");
            std::fs::write(&elsewhere, crate::indented(&left_over)).expect("it is written");
            let no_view = views.join("no-view.json");
            std::fs::write(&no_view, "{}").expect("it is written");
            left_over["resource"]["@id"] = json!("left-over");
            kept.record
                .views
                .save("left-over", &left_over)
                .expect("a view with no stream is written");
            let path = |id| kept.record.views.path(id).expect("a path");
            let (left_over, stays) = (path("left-over"), [path("failing"), elsewhere, no_view]);

            crate::traced::say("rebuild");
            let rebuilt = kept.rebuilt();
            assert_eq!((rebuilt.views, rebuilt.unread.failed.len()), (1, 1));
            assert_eq!(rebuilt.reaped, [left_over]);
            assert!(stays.iter().all(|path| path.exists()), "{stays:?}");
            return;
        };
        let traced = std::fs::read_to_string(&trace).expect("the trace is read");
        std::fs::remove_dir_all(&at).expect("the directory is removed");
        let printed = String::from_utf8_lossy(&ran.stderr);
        assert!(ran.status.success(), "{printed}");

        let (_, rebuild) = traced.split_once("---rebuild---").expect("it is said");
        let mut read: Vec<_> = rebuild
            .lines()
            .filter_map(|line| line.split('"').nth(1)?.split_once("/state/resources/"))
            .filter_map(|(_, path)| path.rsplit('/').next()?.strip_suffix(".json"))
            .collect();
        read.sort_unstable();
        let once = ["elsewhere", "failing", "left-over", "no-view", "written"];
        assert_eq!(read, once);
    }
}
