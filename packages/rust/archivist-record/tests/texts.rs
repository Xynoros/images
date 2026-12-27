//! The anchored texts of a resource: which one its view shows, and the places
//! the index keeps for the others. Each is as an append leaves it and as the
//! log says it when it is read again.

use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::path::PathBuf;
use xynolog::channels::{
    Recorded, YieldCreated, YieldMoved, YieldRepresentationAdded, YieldRepresentationRemoved,
    YieldUpdated,
};
use xynolog::types::AnchoredTextFieldsFormat;
use xynolog_archivist_record::Object;
use xynolog_archivist_record::agents::attribution;
use xynolog_archivist_record::record::Record;
use xynolog_archivist_record::view::{self, Contents};

const ADA: &str = "did:web:kb.example:users:ada";
const READER: &str = "did:web:kb.example:agents:a-reader";
const SCAN: &str = "a-scan";
const SHOWN: &str = "file://scans/a.pdf";

/// The checksums of the bytes the scan has had.
const FIRST: &str = "first";
const SECOND: &str = "second";

/// An event of `C` by `user`, whose payload is held to the type `C` gives it.
fn by<C: Recorded>(user: &str, payload: Value) -> Object {
    serde_json::from_value::<C::Event>(payload.clone()).expect("the payload is its event's");
    let Value::Object(event) = json!({
        "type": C::NAME,
        "resourceId": SCAN,
        "userId": user,
        "version": 1,
        "payload": payload,
    }) else {
        unreachable!("an event is an object")
    };
    event
}

fn event<C: Recorded>(payload: Value) -> Object {
    by::<C>(ADA, payload)
}

fn created() -> Object {
    let by = attribution(ADA, ADA);
    event::<YieldCreated>(json!({
        "name": "A scan",
        "format": "application/pdf",
        "contentChecksum": FIRST,
        "contentByteSize": 27,
        "storageUri": SHOWN,
        "entityTypes": [],
        "isDraft": false,
        "generator": by.generator,
        "creator": by.creator,
        "wasAttributedTo": by.was_attributed_to,
    }))
}

/// Where the text of `content` is.
fn place_of(content: &str) -> String {
    format!("file://texts/{content}.json")
}

/// The text `checksum`, read from `content`.
fn text(content: &str, checksum: &str) -> Value {
    json!({
        "mediaType": AnchoredTextFieldsFormat::ApplicationVndXynologAnchoredTextPlusJson,
        "checksum": checksum,
        "byteSize": 24,
        "rel": "anchored-text",
        "contentChecksum": content,
        "storageUri": place_of(content),
    })
}

fn added(representation: Value) -> Object {
    by::<YieldRepresentationAdded>(READER, json!({ "representation": representation }))
}

fn read_from(content: &str, checksum: &str) -> Object {
    added(text(content, checksum))
}

fn updated(checksum: &str) -> Object {
    event::<YieldUpdated>(json!({ "contentChecksum": checksum, "contentByteSize": 31 }))
}

fn removed(checksum: &str) -> Object {
    event::<YieldRepresentationRemoved>(json!({ "checksum": checksum }))
}

fn moved(from: &str, to: &str) -> Object {
    event::<YieldMoved>(json!({ "fromUri": from, "toUri": to }))
}

/// A file of the scan's that is no text.
fn beside(rel: &str, checksum: &str) -> Object {
    added(json!({
        "mediaType": "application/pdf",
        "checksum": checksum,
        "byteSize": 9,
        "rel": rel,
        "storageUri": format!("file://scans/{checksum}"),
    }))
}

/// The record of a temporary knowledge base, removed when the test ends.
struct Kb {
    dir: PathBuf,
    record: Record,
    rebuilds: usize,
}

impl Kb {
    fn new() -> Kb {
        let dir = std::env::temp_dir().join(format!("xynolog-texts-{}", uuid::Uuid::new_v4()));
        let record = Record::new(&dir.join("tree"), &dir.join("state"));
        Kb {
            dir,
            record,
            rebuilds: 0,
        }
    }

    fn of(events: impl IntoIterator<Item = Object>) -> Kb {
        let mut kb = Kb::new();
        for event in events {
            kb.append(event);
        }
        kb
    }

    /// Append `event`, after which the view and the index are what the log
    /// says when it is read again.
    fn append(&mut self, event: Object) {
        let what = Value::Object(event.clone());
        self.record.append(vec![event]).expect("it is appended");
        let (view, places) = self.read_again();
        assert_eq!(self.view(), view, "the view after {what}");
        assert_eq!(self.places(), places, "the places after {what}");
    }

    /// The view and the entries a rebuild makes, with nothing but the log.
    fn read_again(&mut self) -> (Object, BTreeMap<String, String>) {
        self.rebuilds += 1;
        let state = self.dir.join(format!("state-{}", self.rebuilds));
        let mut record = Record::new(&self.dir.join("tree"), &state);
        let rebuilt = record.rebuild().expect("it is rebuilt");
        assert_eq!(rebuilt.unread.failed, []);
        let view = record.views.get(SCAN).expect("it is read");
        (view.expect("it has a view"), entries(&state))
    }

    fn view(&self) -> Object {
        let view = self.record.views.get(SCAN).expect("the view is read");
        view.expect("it has a view")
    }

    fn places(&self) -> BTreeMap<String, String> {
        entries(&self.dir.join("state"))
    }

    /// The checksum of every representation of `rel` the view shows.
    fn shown(&self, rel: &str) -> Vec<String> {
        let view = self.view();
        let held = view["resource"]["representations"].as_array();
        let held = held.expect("a list").iter();
        held.filter(|held| held["rel"] == rel)
            .map(|held| held["checksum"].as_str().expect("a text").to_owned())
            .collect()
    }

    fn text_shown(&self) -> Option<String> {
        let mut shown = self.shown("anchored-text");
        assert!(shown.len() < 2, "{shown:?}");
        shown.pop()
    }

    fn contents(&self) -> Contents {
        let events = self.record.resource_events(SCAN).expect("they are found");
        Contents::of(events.collect::<Result<_, _>>().expect("they are read"))
    }
}

impl Drop for Kb {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// The storage-uri entries in a state directory: whose each place is.
fn entries(state: &std::path::Path) -> BTreeMap<String, String> {
    let mut found = BTreeMap::new();
    let mut pending = vec![state.join("projections/storage-uri")];
    while let Some(path) = pending.pop() {
        if path.is_dir() {
            let below = std::fs::read_dir(&path).expect("it is listed");
            pending.extend(below.map(|entry| entry.expect("it is an entry").path()));
        } else if path.is_file() {
            let entry = std::fs::read(&path).expect("it is read");
            let entry: Value = serde_json::from_slice(&entry).expect("it is JSON");
            let text = |member: &str| entry[member].as_str().expect("a text").to_owned();
            found.insert(text("uri"), text("resourceId"));
        }
    }
    found
}

#[test]
fn a_resource_shows_the_text_of_the_content_it_has() {
    let mut kb = Kb::of([created()]);
    for (what, event, shown) in [
        ("a text of it", read_from(FIRST, "one"), Some("one")),
        ("new content", updated(SECOND), None),
        ("a text of that", read_from(SECOND, "two"), Some("two")),
        ("the first content again", updated(FIRST), Some("one")),
        (
            "a text of the other, meanwhile",
            read_from(SECOND, "three"),
            Some("one"),
        ),
        ("the other content again", updated(SECOND), Some("three")),
        ("content it never had", updated("third"), None),
    ] {
        kb.append(event);
        assert_eq!(kb.text_shown().as_deref(), shown, "{what}");
    }
    let places = [SHOWN.to_owned(), place_of(FIRST), place_of(SECOND)];
    assert!(kb.places().into_keys().eq(places), "each keeps its place");
}

/// The one that was there is a version, whatever the two have in common.
#[test]
fn a_content_has_one_text_which_is_the_last_added() {
    let mut kb = Kb::of([created(), read_from(FIRST, "one")]);
    let mut in_french = text(FIRST, "one");
    in_french["language"] = json!("fr");
    kb.append(added(in_french));
    let held = |kb: &Kb| kb.view()["resource"]["representations"][1].clone();
    assert_eq!(held(&kb)["language"], "fr", "the same bytes, said anew");
    kb.append(read_from(FIRST, "two"));
    assert_eq!(kb.text_shown().as_deref(), Some("two"));
    assert_eq!(held(&kb).get("language"), None);

    // The bytes of another of its files are no reason to pass a text over.
    kb.append(beside("source", "other"));
    kb.append(read_from(FIRST, "other"));
    assert_eq!(kb.text_shown().as_deref(), Some("other"));
    assert_eq!(kb.shown("source"), ["other"]);
}

#[test]
fn another_file_of_the_bytes_of_the_text_shown_is_not_added() {
    let mut kb = Kb::of([created(), read_from(FIRST, "one")]);
    kb.append(beside("source", "one"));
    assert_eq!(kb.shown("source"), [""; 0]);
    // No view tells of a text that is not shown.
    kb.append(updated(SECOND));
    kb.append(beside("source", "one"));
    assert_eq!(kb.shown("source"), ["one"]);
}

#[test]
fn a_text_that_was_removed_does_not_come_back_with_its_content() {
    let mut kb = Kb::of([
        created(),
        read_from(FIRST, "one"),
        read_from(SECOND, "one"),
        read_from("third", "three"),
        updated(SECOND),
    ]);
    kb.append(removed("one"));
    assert_eq!(kb.text_shown(), None);
    let places = [SHOWN.to_owned(), place_of("third")];
    assert!(kb.places().into_keys().eq(places), "nor does either place");
    kb.append(updated(FIRST));
    assert_eq!(kb.text_shown(), None);
    kb.append(updated("third"));
    assert_eq!(kb.text_shown().as_deref(), Some("three"));
}

#[test]
fn a_text_of_no_content_is_never_shown() {
    let mut of_nothing = text(FIRST, "one");
    of_nothing
        .as_object_mut()
        .expect("an object")
        .remove("contentChecksum");
    let mut kb = Kb::of([created()]);
    kb.append(added(of_nothing));
    assert_eq!(kb.text_shown(), None);
    kb.append(updated(SECOND));
    kb.append(updated(FIRST));
    assert_eq!(kb.text_shown(), None);
}

/// No command records what takes a display away, or adds one. A log may be
/// written by hand.
#[test]
fn a_resource_with_no_display_shows_no_text_and_one_given_it_shows_its_own() {
    let mut kb = Kb::of([created(), read_from(FIRST, "one"), read_from(SECOND, "two")]);
    kb.append(removed(FIRST));
    assert_eq!(kb.text_shown(), None);
    kb.append(beside("display", SECOND));
    assert_eq!(kb.text_shown().as_deref(), Some("two"));
}

#[test]
fn a_text_that_was_moved_comes_back_at_the_place_it_was_moved_to() {
    let mut kb = Kb::of([created(), read_from(FIRST, "one"), updated(SECOND)]);
    kb.append(moved(&place_of(FIRST), "file://texts/filed.json"));
    kb.append(updated(FIRST));
    let shown = &kb.view()["resource"]["representations"][1];
    assert_eq!(shown["storageUri"], "file://texts/filed.json");
}

/// What a content had, and its text, is asked of the stream. The view tells
/// only of what the display has now.
#[test]
fn a_stream_tells_what_contents_there_were_and_the_text_of_each() {
    let kb = Kb::of([
        created(),
        read_from(FIRST, "one"),
        updated(SECOND),
        read_from(SECOND, "two"),
        updated("third"),
        read_from("never", "four"),
    ]);
    let contents = kb.contents();
    let text_of = |content: &str| {
        let text = contents.text_of(content)?;
        Some(text["checksum"].as_str().expect("a text").to_owned())
    };
    for (content, had, text) in [
        (FIRST, true, Some("one")),
        (SECOND, true, Some("two")),
        ("third", true, None),
        ("never", false, Some("four")),
    ] {
        assert_eq!(contents.had(content), had, "{content}");
        assert_eq!(text_of(content).as_deref(), text, "{content}");
    }
}

/// Every added file says it, and the answer to an upload says it as the view
/// does.
#[test]
fn a_file_that_was_added_says_when_it_was_and_by_whom_and_with_what() {
    let pencil = json!([{ "name": "A pencil" }]);
    let mut kb = Kb::of([created()]);
    for representation in [
        text(FIRST, "one"),
        json!({ "mediaType": "text/markdown", "checksum": "two", "rel": "source" }),
    ] {
        let mut event = added(representation.clone());
        event.insert("instrument".into(), pencil.clone());
        let appended = kb.record.append(vec![event]).expect("it is appended");
        let [event] = &appended.events[..] else {
            unreachable!("one was appended")
        };
        let mut expected = representation;
        expected["instrument"] = pencil.clone();
        expected["created"] = event["timestamp"].clone();
        expected["generator"] = json!({ "@type": "Software", "@id": READER });
        assert_eq!(view::added(event), Some(expected.clone()));
        let view = kb.view();
        let held = view["resource"]["representations"].as_array();
        assert!(held.expect("a list").contains(&expected), "{expected}");
    }
    let display = &kb.view()["resource"]["representations"][0];
    for unsaid in ["created", "generator", "instrument"] {
        assert_eq!(display.get(unsaid), None, "{unsaid}");
    }
}

/// Each two of what changes a resource's files, one after the other, and what
/// that leaves after what came before.
#[test]
fn an_append_leaves_what_the_log_says_whatever_came_before() {
    let steps = [
        updated(FIRST),
        updated(SECOND),
        read_from(FIRST, "one"),
        read_from(FIRST, "two"),
        read_from(SECOND, "two"),
        removed("one"),
        removed("two"),
        removed(FIRST),
        beside("display", SECOND),
        beside("source", "two"),
        moved(&place_of(FIRST), &place_of("moved")),
        moved(&place_of("moved"), &place_of(FIRST)),
    ];
    let mut kb = Kb::of([created()]);
    for first in &steps {
        for second in &steps {
            kb.append(first.clone());
            kb.append(second.clone());
        }
    }
}

/// Its view names the text it shows, and no other.
#[test]
fn a_rebuild_keeps_the_places_of_a_stream_it_cannot_read_that_its_view_names() {
    let mut kb = Kb::of([
        created(),
        read_from(FIRST, "one"),
        updated(SECOND),
        read_from(SECOND, "two"),
    ]);
    let stream = format!("resources/{SCAN}")
        .parse()
        .expect("a stream's name");
    let stream = kb.record.log.stream_dir(&stream);
    std::fs::rename(&stream, kb.dir.join("aside")).expect("it is put aside");
    std::os::unix::fs::symlink(&stream, &stream).expect("a link to itself is made");
    let rebuilt = kb.record.rebuild().expect("the rest is rebuilt");
    assert_eq!(rebuilt.unread.failed.len(), 1);
    let places = [SHOWN.to_owned(), place_of(SECOND)];
    assert!(kb.places().into_keys().eq(places));
}
