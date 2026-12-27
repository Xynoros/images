//! The Smelter's rules, held over histories nobody wrote.
//!
//! `smelter.rs` holds each rule to a knowledge base someone thought to write.
//! These hold what is to be so of every history: proptest makes the
//! histories, and shrinks one that fails to the least that still does.
//!
//! A history here is a list of changes to a knowledge base, each of which the
//! Archivist records one event of. It is well formed, as a record is: a
//! resource is made before anything else happens to it, nothing happens to an
//! archived resource but its unarchiving and its being given bytes or another
//! file, an anchored text is of bytes its resource has or had and is another
//! than the one those had, and an annotation has an id no other has and is
//! removed once. A Smelter is delivered the events in their order: all of them
//! or some, once or twice, having caught up before the next change or still at
//! work on the one before.
//!
//! The index is held to a fold written here, which shares nothing with the
//! Smelter's code and works nothing out of bytes or of a quote. Each of the
//! bytes and each anchored text a resource may be given is stated with what it
//! comes to, and each quote with whether it quotes text. From those the fold
//! says what an index is to hold: a resource has points if and only if it is
//! not archived and its bytes, or its anchored text of them, give text, the
//! points carry the checksums of both, the media type of its bytes and its
//! entity types, and an annotation has a point if and only if its resource is
//! not archived and it quotes text, which carries the entity types its body
//! states. A resource that is not archived, whose type has text and which has
//! none, is remembered as declined, by the same checksums and type and the
//! reason.
//!
//! **A document that waits for a text of the bytes it has is decided nothing
//! of,** and the index holds of it what it held before: what was last decided
//! of it since it was last archived. A Smelter that took a change after a later
//! one was made, or never, may have made any decision there was to make at some
//! time, or none, and the document is held to that much.
//!
//! One property begins a reconcile in the middle of a history, and goes on
//! making changes while the reconcile reads and works. What a reconcile plans,
//! it plans from what it read, and a piece of that work whose resource an
//! event has arrived for since asks the record again when its turn comes. So
//! nothing a later event did is undone, whatever the later events are.

mod rig;

use std::collections::{BTreeMap, BTreeSet};
use std::future::Future;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use proptest::prelude::*;
use proptest::sample::{Index as Pick, subsequence};
use proptest::test_runner::Config;
use serde_json::{Map, Value, json};
use tokio::task::yield_now;
use xynolog_service::follower::Cursors;

use rig::{Index, Kept, Rig, Setup, World, checksum_of, declining, read_from_pixels, saying};

const RESOURCES: [&str; 3] = ["res-a", "res-b", "res-c"];
const ENTITY_TYPES: [&str; 3] = ["Person", "Place", "Treaty"];

/// The most changes a history is of.
const MOST_CHANGES: usize = 16;

/// A media type whose bytes are its text.
const MARKDOWN: &str = "text/markdown";
/// Another.
const PLAIN: &str = "text/plain";
/// A media type whose text is derived: its anchored text, once it has one.
const PDF: &str = "application/pdf";
/// A media type that has no text.
const PNG: &str = "image/png";
/// The media types whose resources have text: the ones a Smelter that starts
/// sets out to index.
const WITH_TEXT: [&str; 3] = [MARKDOWN, PLAIN, PDF];

/// The most turns a scenario gives a reconcile to ask for the catalog. Its
/// read of the index, which comes first, takes far fewer.
const TURNS: usize = 100_000;

/// What the bytes of a resource come to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ComeTo {
    /// They are its text.
    Text,
    /// Nothing is indexed of them, for this reason.
    Nothing(&'static str),
    /// Whatever the anchored text of them comes to, once there is one.
    ItsAnchoredText,
}

/// Bytes a resource may be given, the media type they are stored under, and
/// what they come to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Stored {
    data: &'static [u8],
    media_type: &'static str,
    come_to: ComeTo,
}

/// An anchored text a document may be given.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AnchoredText {
    WrittenOut(&'static str),
    FromPixels(&'static str),
    /// One that has nothing in it but white space.
    Blank,
    /// One that says why its document gave no text.
    Declined(&'static str),
}

impl AnchoredText {
    fn bytes(self) -> Vec<u8> {
        match self {
            AnchoredText::WrittenOut(words) => saying(words),
            AnchoredText::FromPixels(words) => read_from_pixels(words),
            AnchoredText::Blank => saying(" \n "),
            AnchoredText::Declined(reason) => declining(reason),
        }
    }

    /// Why nothing is indexed of it: `None` for one with text.
    fn declined(self) -> Option<&'static str> {
        match self {
            AnchoredText::WrittenOut(_) | AnchoredText::FromPixels(_) => None,
            AnchoredText::Blank => Some("empty"),
            AnchoredText::Declined(reason) => Some(reason),
        }
    }
}

/// Every anchored text a document here may be given.
const ANCHORED_TEXTS: [AnchoredText; 5] = [
    AnchoredText::WrittenOut("The treaty of 1804 was signed at St. Louis."),
    AnchoredText::FromPixels("The treaty of 1804 was signed at St. Louis."),
    AnchoredText::FromPixels("Tke treaty af 1804"),
    AnchoredText::Blank,
    AnchoredText::Declined("no-text-layer"),
];

/// Everything a resource here may be given.
const CONTENTS: [Stored; 8] = [
    Stored {
        data: b"# The treaty of 1804\n\nSigned at St. Louis, and disputed ever after.\n",
        media_type: MARKDOWN,
        come_to: ComeTo::Text,
    },
    Stored {
        data: b"Black Hawk led a band of the Sauk back across the Mississippi in 1832.",
        media_type: MARKDOWN,
        come_to: ComeTo::Text,
    },
    // The same bytes under another type that has text: a resource recorded again with them has other points.
    Stored {
        data: b"Black Hawk led a band of the Sauk back across the Mississippi in 1832.",
        media_type: PLAIN,
        come_to: ComeTo::Text,
    },
    // One character, and it is not white space: a text.
    Stored {
        data: b"\x1f",
        media_type: MARKDOWN,
        come_to: ComeTo::Text,
    },
    Stored {
        data: " \n\t\u{85}\u{3000}".as_bytes(),
        media_type: MARKDOWN,
        come_to: ComeTo::Nothing("empty"),
    },
    Stored {
        data: b"%PDF-1.7 one document",
        media_type: PDF,
        come_to: ComeTo::ItsAnchoredText,
    },
    Stored {
        data: b"%PDF-1.7 another document",
        media_type: PDF,
        come_to: ComeTo::ItsAnchoredText,
    },
    Stored {
        data: b"\x89PNG\r\n\x1a\n and nothing a reader of text reads",
        media_type: PNG,
        come_to: ComeTo::Nothing("no-extractor"),
    },
];

/// The quotes that quote text. The last is one character, and it is not
/// white space.
const QUOTED: [&str; 3] = ["Black Hawk", "the treaty of 1804", "\u{feff}"];
/// Every quote an annotation here may have. The last three quote no text: no
/// quote at all, an empty one, white space alone.
const QUOTES: [Option<&str>; 6] = [
    Some(QUOTED[0]),
    Some(QUOTED[1]),
    Some(QUOTED[2]),
    None,
    Some(""),
    Some(" \t\u{85}\u{3000}"),
];

/// One change to a knowledge base, which the Archivist records one event of.
#[derive(Debug, Clone)]
enum Change {
    /// A resource is given bytes: it is made, where there was none.
    Put(&'static str, Stored),
    /// A resource is given a file beside its display.
    AddFile(&'static str, Stored),
    /// A resource is given an anchored text of these bytes, which it has or
    /// had.
    AddText(&'static str, &'static [u8], AnchoredText),
    Tag(&'static str, &'static str),
    Untag(&'static str, &'static str),
    Archive(&'static str),
    Unarchive(&'static str),
    /// An annotation, quoting this text, or of its resource whole.
    Annotate(&'static str, String, Option<&'static str>),
    /// An annotation's body is given these entity types, in place of those it stated.
    Retag(&'static str, String, Vec<&'static str>),
    Unannotate(&'static str, String),
}

/// Make a change to a knowledge base, and answer the event the Archivist
/// records of it.
fn made(world: &World, change: &Change) -> Value {
    match change {
        Change::Put(resource, stored) => world.put(resource, stored.data, stored.media_type),
        Change::AddFile(resource, stored) => {
            world.add_file(resource, stored.data, stored.media_type)
        }
        Change::AddText(resource, data, text) => {
            world.add_text_of(resource, &checksum_of(data), &text.bytes())
        }
        Change::Tag(resource, entity_type) => world.tag(resource, entity_type),
        Change::Untag(resource, entity_type) => world.untag(resource, entity_type),
        Change::Archive(resource) => world.archive(resource),
        Change::Unarchive(resource) => world.unarchive(resource),
        Change::Annotate(resource, annotation, quote) => {
            world.annotate(resource, annotation, *quote, &[])
        }
        Change::Retag(resource, annotation, entity_types) => {
            world.retag(resource, annotation, entity_types)
        }
        Change::Unannotate(resource, annotation) => world.unannotate(resource, annotation),
    }
}

#[derive(Debug, Clone)]
struct History {
    /// The changes, in the order they are made.
    changes: Vec<Change>,
    /// For each change, whether a Smelter that follows has applied all it was
    /// delivered before the next change is made.
    caught_up: Vec<bool>,
    /// For each change, whether a Smelter that was not always following was
    /// delivered its event.
    heard: Vec<bool>,
}

/// What is drawn for one change: which resource, which kind of change among
/// those it may have, and what that change is made of.
#[derive(Debug, Clone)]
struct Drawn {
    resource: Pick,
    kind: Pick,
    content: Pick,
    document: Pick,
    text: Pick,
    entity_type: Pick,
    quote: Pick,
    annotation: Pick,
    retagged: Vec<&'static str>,
}

fn drawn_change() -> impl Strategy<Value = Drawn> {
    (
        any::<Pick>(),
        any::<Pick>(),
        any::<Pick>(),
        any::<Pick>(),
        any::<Pick>(),
        any::<Pick>(),
        any::<Pick>(),
        any::<Pick>(),
        subsequence(ENTITY_TYPES.to_vec(), 0..=2),
    )
        .prop_map(
            |(
                resource,
                kind,
                content,
                document,
                text,
                entity_type,
                quote,
                annotation,
                retagged,
            )| Drawn {
                resource,
                kind,
                content,
                document,
                text,
                entity_type,
                quote,
                annotation,
                retagged,
            },
        )
}

#[derive(Debug, Clone, Copy)]
enum Kind {
    Put,
    AddFile,
    AddText,
    Tag,
    Untag,
    Archive,
    Unarchive,
    Annotate,
    Retag,
    Unannotate,
}

/// What may happen to a resource that is there and is not archived, whether
/// or not it has an annotation or was ever a document.
const WHATEVER_IS_ON_IT: [Kind; 6] = [
    Kind::Put,
    Kind::AddFile,
    Kind::Tag,
    Kind::Untag,
    Kind::Archive,
    Kind::Annotate,
];

/// The bytes of a document, and the anchored text of them it was given last.
type Document = (&'static [u8], Option<AnchoredText>);

/// What has happened in a history that is being made: what the next change is
/// kept well formed by.
#[derive(Default)]
struct SoFar {
    there: BTreeSet<&'static str>,
    archived: BTreeSet<&'static str>,
    /// The annotations on each resource that were not removed.
    on: BTreeMap<&'static str, Vec<String>>,
    /// The documents each resource is or was, the last one last, and the
    /// anchored text each has.
    documents: BTreeMap<&'static str, Vec<Document>>,
    minted: u64,
}

impl SoFar {
    /// The next change to `resource`, as `drawn` picks it among those it may
    /// have by what has happened so far, which is added to.
    fn change(&mut self, resource: &'static str, drawn: &Drawn) -> Change {
        let on = self.on.get(resource).cloned().unwrap_or_default();
        let mut kinds: Vec<Kind> = if !self.there.contains(resource) {
            vec![Kind::Put]
        } else if self.archived.contains(resource) {
            vec![Kind::Unarchive, Kind::Put, Kind::AddFile]
        } else if on.is_empty() {
            WHATEVER_IS_ON_IT.to_vec()
        } else {
            [&WHATEVER_IS_ON_IT[..], &[Kind::Retag, Kind::Unannotate]].concat()
        };
        if self.documents.contains_key(resource) {
            // As often as the bytes a text is of, whose two documents are two of eight.
            kinds.extend([Kind::AddText; 3]);
        }
        match *drawn.kind.get(&kinds) {
            Kind::Put => {
                self.there.insert(resource);
                self.on.entry(resource).or_default();
                let stored = *drawn.content.get(&CONTENTS);
                if stored.come_to == ComeTo::ItsAnchoredText {
                    let documents = self.documents.entry(resource).or_default();
                    let had = documents.iter().position(|(data, _)| *data == stored.data);
                    let text = had.and_then(|had| documents.remove(had).1);
                    documents.push((stored.data, text));
                }
                Change::Put(resource, stored)
            }
            Kind::AddText => {
                let documents = self
                    .documents
                    .get_mut(resource)
                    .expect("a resource that was a document");
                let which = drawn.document.index(documents.len());
                let (data, text) = &mut documents[which];
                let others: Vec<AnchoredText> = ANCHORED_TEXTS
                    .into_iter()
                    .filter(|other| Some(*other) != *text)
                    .collect();
                let given = *drawn.text.get(&others);
                *text = Some(given);
                Change::AddText(resource, data, given)
            }
            Kind::AddFile => Change::AddFile(resource, *drawn.content.get(&CONTENTS)),
            Kind::Tag => Change::Tag(resource, drawn.entity_type.get(&ENTITY_TYPES)),
            Kind::Untag => Change::Untag(resource, drawn.entity_type.get(&ENTITY_TYPES)),
            Kind::Archive => {
                self.archived.insert(resource);
                Change::Archive(resource)
            }
            Kind::Unarchive => {
                self.archived.remove(resource);
                Change::Unarchive(resource)
            }
            Kind::Annotate => {
                // An id no other annotation has: an annotation is on one resource, and is not made again once it is removed.
                self.minted += 1;
                let annotation = format!("ann-{}", self.minted);
                self.on
                    .entry(resource)
                    .or_default()
                    .push(annotation.clone());
                Change::Annotate(resource, annotation, *drawn.quote.get(&QUOTES))
            }
            Kind::Retag => Change::Retag(
                resource,
                drawn.annotation.get(&on).clone(),
                drawn.retagged.clone(),
            ),
            Kind::Unannotate => {
                let annotation = drawn.annotation.get(&on).clone();
                self.on
                    .entry(resource)
                    .or_default()
                    .retain(|kept| *kept != annotation);
                Change::Unannotate(resource, annotation)
            }
        }
    }
}

/// A well-formed history of two or three resources.
fn histories() -> impl Strategy<Value = History> {
    (
        subsequence(RESOURCES.to_vec(), 2..=3),
        prop::collection::vec(drawn_change(), 1..=MOST_CHANGES),
    )
        .prop_flat_map(|(resources, drawn)| {
            let length = drawn.len();
            (
                Just(resources),
                Just(drawn),
                prop::collection::vec(any::<bool>(), length),
                prop::collection::vec(any::<bool>(), length),
            )
        })
        .prop_map(|(resources, drawn, caught_up, heard)| {
            let mut so_far = SoFar::default();
            let changes = drawn
                .iter()
                .map(|drawn| so_far.change(drawn.resource.get(&resources), drawn))
                .collect();
            History {
                changes,
                caught_up,
                heard,
            }
        })
}

/// What was read of a resource: the checksum of its bytes, that of its
/// anchored text where its text is one, and the media type of its bytes.
type Source = (String, Option<String>, String);

/// What a resource's points say of it: what they were made from, whether that
/// was read from pixels, and its entity types.
type Points = (Source, bool, BTreeSet<String>);

/// What an index holds, as far as the fold says it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
struct Holds {
    /// Each resource that has points.
    resources: BTreeMap<String, Points>,
    /// Each resource the index remembers declining: what was read, and the
    /// reason.
    declined: BTreeMap<String, (Source, String)>,
    /// Each annotation that has a point: the resource it is on, the text it
    /// quotes, and its entity types.
    annotations: BTreeMap<String, (String, String, BTreeSet<String>)>,
}

impl Holds {
    /// What is held of one resource, its annotations left out, taken out.
    fn taken(&mut self, resource: &str) -> Holds {
        let mut taken = Holds::default();
        taken
            .resources
            .extend(self.resources.remove_entry(resource));
        taken.declined.extend(self.declined.remove_entry(resource));
        taken
    }
}

/// What is decided of a resource by the text it has.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Decision {
    source: Source,
    from_pixels: bool,
    /// Why it is skipped, where it is.
    declined: Option<&'static str>,
}

/// A knowledge base after a history, as far as the fold reads it.
#[derive(Default)]
struct Folded {
    /// The bytes each resource has.
    stored: BTreeMap<&'static str, Stored>,
    /// Each anchored text, by its resource and the bytes it is of.
    texts: BTreeMap<(&'static str, &'static [u8]), AnchoredText>,
    entity_types: BTreeMap<&'static str, BTreeSet<String>>,
    archived: BTreeSet<&'static str>,
    /// What was last decided of each resource since it was last archived, by
    /// a Smelter that took each change before the next was made.
    decided: BTreeMap<&'static str, Decision>,
    /// Every decision there was to make of a resource at some time.
    ever: BTreeMap<&'static str, Vec<Decision>>,
    /// Each annotation that quotes text and was not removed: the resource it
    /// is on, and the text.
    quoting: BTreeMap<String, (&'static str, &'static str)>,
    /// The entity types the body of each annotation that was not removed states.
    tagged: BTreeMap<String, BTreeSet<String>>,
}

/// A knowledge base after these changes. It shares nothing with the
/// Smelter's code.
fn folded(changes: &[Change]) -> Folded {
    let mut folded = Folded::default();
    for change in changes {
        match change {
            Change::Put(resource, stored) => {
                folded.stored.insert(resource, *stored);
                folded.entity_types.entry(resource).or_default();
                folded.decide(resource);
            }
            Change::AddText(resource, data, text) => {
                folded.texts.insert((resource, data), *text);
                folded.decide(resource);
            }
            // What is indexed is the display.
            Change::AddFile(..) => {}
            Change::Tag(resource, entity_type) => {
                folded
                    .entity_types
                    .entry(resource)
                    .or_default()
                    .insert((*entity_type).to_owned());
            }
            Change::Untag(resource, entity_type) => {
                folded
                    .entity_types
                    .entry(resource)
                    .or_default()
                    .remove(*entity_type);
            }
            Change::Archive(resource) => {
                folded.archived.insert(resource);
                folded.decided.remove(resource);
            }
            Change::Unarchive(resource) => {
                folded.archived.remove(resource);
                folded.decide(resource);
            }
            Change::Annotate(resource, annotation, quote) => {
                // An annotation is made with a body that states no entity type.
                folded.tagged.insert(annotation.clone(), BTreeSet::new());
                if let Some(quote) = quote.filter(|quote| QUOTED.contains(quote)) {
                    folded.quoting.insert(annotation.clone(), (resource, quote));
                }
            }
            Change::Retag(_, annotation, entity_types) => {
                folded.tagged.insert(
                    annotation.clone(),
                    entity_types
                        .iter()
                        .map(|&entity_type| entity_type.to_owned())
                        .collect(),
                );
            }
            Change::Unannotate(_, annotation) => {
                folded.quoting.remove(annotation);
                folded.tagged.remove(annotation);
            }
        }
    }
    folded
}

impl Folded {
    /// What is decided of a resource now: `None` where it waits for a text of
    /// the bytes it has, and of an archived one.
    fn decision(&self, resource: &'static str) -> Option<Decision> {
        if self.archived.contains(resource) {
            return None;
        }
        let stored = self.stored[resource];
        let (text, declined) = match stored.come_to {
            ComeTo::Text => (None, None),
            ComeTo::Nothing(reason) => (None, Some(reason)),
            ComeTo::ItsAnchoredText => {
                let text = *self.texts.get(&(resource, stored.data))?;
                (Some(text), text.declined())
            }
        };
        Some(Decision {
            source: (
                checksum_of(stored.data),
                text.map(|text| checksum_of(&text.bytes())),
                stored.media_type.to_owned(),
            ),
            from_pixels: matches!(text, Some(AnchoredText::FromPixels(_))),
            declined,
        })
    }

    fn decide(&mut self, resource: &'static str) {
        if let Some(decision) = self.decision(resource) {
            self.ever
                .entry(resource)
                .or_default()
                .push(decision.clone());
            self.decided.insert(resource, decision);
        }
    }

    /// The resources that wait for a text of the bytes they have.
    fn waiting(&self) -> Vec<&'static str> {
        self.stored
            .keys()
            .copied()
            .filter(|resource| {
                !self.archived.contains(resource) && self.decision(resource).is_none()
            })
            .collect()
    }

    /// What an index holds of a resource this was decided of, its annotations
    /// left out.
    fn held(&self, resource: &str, decision: &Decision) -> Holds {
        let mut held = Holds::default();
        let Decision {
            source,
            from_pixels,
            declined,
        } = decision.clone();
        match declined {
            None => {
                let points = (source, from_pixels, self.entity_types[resource].clone());
                held.resources.insert(resource.to_owned(), points);
            }
            // A type with no text is told from the catalog, and nothing is remembered of it.
            Some("no-extractor") => {}
            Some(reason) => {
                held.declined
                    .insert(resource.to_owned(), (source, reason.to_owned()));
            }
        }
        held
    }

    /// What an index is to hold, made by a Smelter that took each change
    /// before the next was made.
    fn index(&self) -> Holds {
        let mut holds = Holds::default();
        for (resource, decision) in &self.decided {
            let held = self.held(resource, decision);
            holds.resources.extend(held.resources);
            holds.declined.extend(held.declined);
        }
        for (annotation, (on, quote)) in &self.quoting {
            if !self.archived.contains(on) {
                holds.annotations.insert(
                    annotation.clone(),
                    (
                        (*on).to_owned(),
                        (*quote).to_owned(),
                        self.tagged[annotation].clone(),
                    ),
                );
            }
        }
        holds
    }

    /// The same, of an index that was filled at once from the knowledge base
    /// as it is: it holds nothing of a document that waits for a text.
    fn index_filled(&self) -> Holds {
        let mut holds = self.index();
        for resource in self.waiting() {
            holds.taken(resource);
        }
        holds
    }

    /// Hold an index to what this knowledge base says, where the changes may
    /// have been taken late or missed. `unread` names a resource whose bytes
    /// cannot be read, of which it is to hold nothing whatever they are.
    fn assert_is_what(&self, mut held: Holds, unread: Option<&str>) {
        let mut said = self.index_filled();
        if let Some(unread) = unread {
            said.taken(unread);
        }
        for resource in self.waiting() {
            if Some(resource) == unread {
                continue;
            }
            let kept = held.taken(resource);
            let mut ever = self.ever.get(resource).into_iter().flatten();
            assert!(
                kept == Holds::default()
                    || ever.any(|decision| self.held(resource, decision) == kept),
                "{resource} waits for a text, and nothing it ever had says {kept:?}"
            );
        }
        assert_eq!(held, said);
    }

    /// The signal of a decision on `smelt:settled`.
    fn signal(resource: &str, decision: &Decision) -> rig::Signal {
        let outcome = if decision.declined.is_some() {
            "skipped"
        } else {
            "indexed"
        };
        (
            resource.to_owned(),
            decision.source.0.clone(),
            outcome.to_owned(),
            decision.declined.map(str::to_owned),
        )
    }

    /// What a reconcile is to report where it finds the index as it should
    /// be, with this many resources that have points. Nothing is mended. A
    /// resource that is not archived, whose type has text and which has none,
    /// is remembered as declined or waits for one: no start sets out to index
    /// it.
    fn at_rest(&self, indexed: usize) -> Value {
        let eligible = self
            .stored
            .iter()
            .filter(|(resource, stored)| {
                !self.archived.contains(*resource) && WITH_TEXT.contains(&stored.media_type)
            })
            .count();
        json!({
            "resourcesEmbedded": 0,
            "resourcesSkipped": {},
            "resourcesUnavailable": 0,
            "resourcesFailed": 0,
            "resourcesRestamped": 0,
            "resourceVectorsDeleted": 0,
            "annotationsEmbedded": 0,
            "annotationsRestamped": 0,
            "annotationVectorsDeleted": 0,
            "resourcesEligible": eligible,
            "resourcesIndexed": indexed,
        })
    }
}

/// What an index holds, read as the fold states it.
async fn holds(rig: &Rig) -> Holds {
    let indexed = rig.indexed().await;
    Holds {
        resources: indexed
            .stamps
            .into_iter()
            .map(|(resource, stamp)| {
                (
                    resource,
                    (
                        (
                            stamp.content_checksum.expect("a point says its bytes"),
                            stamp.anchored_text_checksum,
                            stamp.media_type.expect("a point says their media type"),
                        ),
                        stamp.machine_read,
                        stamp.entity_types.into_iter().collect(),
                    ),
                )
            })
            .collect(),
        declined: indexed
            .declined
            .into_iter()
            .map(|(resource, kept)| {
                (
                    resource,
                    (
                        (
                            kept.content_checksum,
                            kept.anchored_text_checksum,
                            kept.media_type,
                        ),
                        kept.reason,
                    ),
                )
            })
            .collect(),
        annotations: indexed
            .annotations
            .into_iter()
            .map(|(annotation, point)| {
                (
                    annotation,
                    (
                        point.resource,
                        point.text,
                        point.entity_types.into_iter().collect(),
                    ),
                )
            })
            .collect(),
    }
}

/// An event whose payload says nothing true but which annotation it is of, and
/// what the file it adds is for: those are the event's own to say, and are kept.
fn lying(mut event: Value) -> Value {
    let payload = event["payload"]
        .as_object()
        .expect("an event's payload")
        .clone();
    let mut lie = Map::from_iter([
        ("name".to_owned(), json!("A name it never had")),
        ("format".to_owned(), json!("image/gif")),
        ("contentChecksum".to_owned(), json!("0".repeat(64))),
        ("entityType".to_owned(), json!("Nobody")),
        ("operations".to_owned(), json!([])),
    ]);
    for name in ["annotation", "annotationId"] {
        if let Some(kept) = payload.get(name) {
            lie.insert(name.to_owned(), kept.clone());
        }
    }
    if let Some(added) = payload.get("representation") {
        lie.insert(
            "representation".to_owned(),
            json!({"rel": added["rel"], "mediaType": "image/gif", "checksum": "0".repeat(64), "contentChecksum": "1".repeat(64)}),
        );
    }
    event["payload"] = Value::Object(lie);
    event
}

/// Make these changes with a Smelter following: each change's event is
/// delivered as the change is made. Where `caught_up` says so, the Smelter has
/// applied all it was delivered before the next change is made. Where it does
/// not, it is given one turn, and the next change is made while it works.
async fn followed(rig: &Rig, changes: &[Change], caught_up: &[bool]) {
    for (change, waited_for) in changes.iter().zip(caught_up) {
        rig.deliver(&[made(&rig.world, change)]);
        if *waited_for {
            rig.settled().await;
        } else {
            yield_now().await;
        }
    }
    rig.settled().await;
}

/// A reconcile of an index that holds what it should reports that, asks the
/// provider for nothing and changes nothing.
async fn nothing_is_left_to_mend(rig: &Rig, said: &Folded) {
    let (before, asked) = (rig.indexed().await, rig.provider.asked().len());
    let again = rig.smelter.reconcile().await.expect("the reconcile ends");
    assert_eq!(
        serde_json::to_value(&again).expect("a summary is written"),
        said.at_rest(before.stamps.len())
    );
    assert_eq!(rig.provider.asked().len(), asked);
    assert_eq!(rig.indexed().await, before);
}

/// Run a scenario to its end, on a runtime of its own: each case is a
/// Smelter's whole life.
fn run(scenario: impl Future<Output = ()>) {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("a runtime")
        .block_on(scenario);
}

// Every case runs a Smelter to rest many times over; and nothing is kept between runs, so a run reads nothing a run
// before it wrote.
proptest! {
    #![proptest_config(Config { cases: 50, failure_persistence: None, ..Config::default() })]

    #[test]
    fn a_smelter_that_followed_a_history_holds_what_the_knowledge_base_says(history in histories()) {
        run(async {
            let rig = Rig::start(Setup::default()).await;
            followed(&rig, &history.changes, &history.caught_up).await;

            // Every event was applied: one that failed is passed by, and not counted.
            assert_eq!(rig.smelter.events_processed(), history.changes.len() as u64);
            folded(&history.changes).assert_is_what(holds(&rig).await, None);
        });
    }

    #[test]
    fn an_event_delivered_twice_in_a_row_changes_nothing_the_second_time(history in histories()) {
        run(async {
            let (once, twice) = (Rig::start(Setup::default()).await, Rig::start(Setup::default()).await);
            for change in &history.changes {
                once.happened(&[made(&once.world, change)]).await;
                let event = made(&twice.world, change);
                twice.happened(&[event.clone(), event]).await;
                assert_eq!(twice.indexed().await, once.indexed().await);
            }

            // The second of each is at its resource's cursor, and is dropped.
            assert_eq!(twice.smelter.events_processed(), history.changes.len() as u64);
            assert_eq!(holds(&twice).await, folded(&history.changes).index());
        });
    }

    #[test]
    fn a_reconcile_begun_in_the_middle_of_a_history_undoes_nothing_a_later_event_did(
        history in histories(),
        begun_after in 0..=MOST_CHANGES,
        read_after in 0..=MOST_CHANGES,
    ) {
        // The reconcile begins after this many changes: after every one, where the history has fewer.
        let begun = begun_after.min(history.changes.len());
        let (before, after) = history.changes.split_at(begun);
        run(async {
            let rig = Rig::start(Setup::default()).await;
            followed(&rig, before, &history.caught_up[..begun]).await;

            let ended = AtomicBool::new(false);
            let (mended, ()) = tokio::join!(
                async {
                    let mended = rig.smelter.reconcile().await;
                    ended.store(true, Ordering::SeqCst);
                    mended
                },
                async {
                    for (at, change) in after.iter().enumerate() {
                        // From this change on, each is one the reconcile did not read of the catalog.
                        if at == read_after {
                            let read = || ended.load(Ordering::SeqCst) || !rig.asked("browse:resources-requested").is_empty();
                            for _ in 0..TURNS {
                                if read() {
                                    break;
                                }
                                yield_now().await;
                            }
                            assert!(read(), "the reconcile had neither asked for the catalog nor ended after {TURNS} turns");
                        }
                        // The reconcile and the Smelter's lanes are given a turn, and the next change is made while they work.
                        yield_now().await;
                        rig.deliver(&[made(&rig.world, change)]);
                    }
                }
            );
            let mended = mended.expect("the reconcile ends");
            rig.settled().await;

            assert_eq!(mended.resources_failed, 0);
            // A document given one file after another while its text is read is unread, and the event of the last of
            // them is taken later.
            let replaced = after.iter().any(|change| matches!(change, Change::Put(..) | Change::AddText(..)));
            assert!(replaced || mended.resources_unavailable == 0);
            // What the reconcile did is counted among no events.
            assert_eq!(rig.smelter.events_processed(), history.changes.len() as u64);
            folded(&history.changes).assert_is_what(holds(&rig).await, None);
        });
    }

    #[test]
    fn a_reconcile_mends_what_was_missed_and_fills_a_cleared_index_and_a_second_finds_nothing_to_mend(
        history in histories(),
    ) {
        let said = folded(&history.changes);
        let filled = said.index_filled();
        run(async {
            let rig = Rig::start(Setup::default()).await;
            // A Smelter that heard some of the history, and missed the rest of it.
            for (change, heard) in history.changes.iter().zip(&history.heard) {
                let event = made(&rig.world, change);
                if *heard {
                    rig.happened(&[event]).await;
                }
            }

            let mended = rig.smelter.reconcile().await.expect("the reconcile ends");
            assert_eq!((mended.resources_unavailable, mended.resources_failed), (0, 0));
            said.assert_is_what(holds(&rig).await, None);
            nothing_is_left_to_mend(&rig, &said).await;

            // The index was cleared while the Smelter was stopped: it starts with a new one. Its cursors are forgotten
            // with the index, and its start is a reconcile.
            let kept = rig.kept();
            rig.close().await;
            Cursors::new(kept.cursors.clone()).keep(&BTreeMap::new()).expect("the cursors are forgotten");
            let later = Rig::start_with(Kept { index: Arc::new(Index::default()), ..kept }, Setup::default()).await;
            later.started().await;
            let did = later.smelter.reconcile_state().summary.expect("the start's reconcile is done");
            assert_eq!(did.resources_embedded, filled.resources.len() as u64);
            assert_eq!(did.annotations_embedded, filled.annotations.len() as u64);
            assert_eq!(holds(&later).await, filled);
            nothing_is_left_to_mend(&later, &said).await;
        });
    }

    #[test]
    fn nothing_in_an_events_payload_but_its_annotation_and_what_an_added_file_is_for_changes_what_is_indexed(history in histories()) {
        run(async {
            let (told, lied_to) = (Rig::start(Setup::default()).await, Rig::start(Setup::default()).await);
            for change in &history.changes {
                told.happened(&[made(&told.world, change)]).await;
                lied_to.happened(&[lying(made(&lied_to.world, change))]).await;
            }

            assert_eq!(lied_to.smelter.events_processed(), history.changes.len() as u64);
            assert_eq!(lied_to.indexed().await, told.indexed().await);
            assert_eq!(lied_to.signals(), told.signals());
        });
    }

    #[test]
    fn at_every_step_of_a_history_the_index_holds_what_was_last_decided_of_each_resource(history in histories()) {
        run(async {
            let rig = Rig::start(Setup::default()).await;
            for (so_far, change) in history.changes.iter().enumerate() {
                rig.happened(&[made(&rig.world, change)]).await;
                assert_eq!(holds(&rig).await, folded(&history.changes[..=so_far]).index());
            }
        });
    }

    #[test]
    fn a_resource_whose_bytes_cannot_be_read_is_decided_nothing_of_and_holds_up_no_other(
        history in histories(),
        unread in prop::sample::select(RESOURCES.to_vec()),
    ) {
        run(async {
            let rig = Rig::start(Setup::default()).await;
            rig.world.held().unread.insert(unread.to_owned());
            followed(&rig, &history.changes, &history.caught_up).await;

            // An event of the resource that cannot be read is applied all the same: it is no failure.
            assert_eq!(rig.smelter.events_processed(), history.changes.len() as u64);
            // Its annotations have their points, which are made of no byte of it, and every other resource has its own.
            folded(&history.changes).assert_is_what(holds(&rig).await, Some(unread));
            assert!(rig.signals().iter().all(|(resource, ..)| resource != unread));
        });
    }

    #[test]
    fn the_last_signal_of_each_resource_is_the_decision_for_the_text_it_has(history in histories()) {
        run(async {
            let rig = Rig::start(Setup::default()).await;
            followed(&rig, &history.changes, &history.caught_up).await;

            let mut last = BTreeMap::new();
            for signal in rig.signals() {
                last.insert(signal.0.clone(), signal);
            }
            // Every resource was made, and so was to be indexed: each that is not archived has a decision, `indexed` or
            // `skipped` with its reason, unless it waits for a text. Of one that waits, whatever was signalled is a
            // decision there was to make.
            let said = folded(&history.changes);
            last.retain(|resource, _| !said.archived.contains(resource.as_str()));
            for resource in said.waiting() {
                if let Some(signal) = last.remove(resource) {
                    let mut ever = said.ever.get(resource).into_iter().flatten();
                    assert!(ever.any(|decision| Folded::signal(resource, decision) == signal), "{signal:?}");
                }
            }
            let decisions: BTreeMap<String, rig::Signal> = said
                .stored
                .keys()
                .filter_map(|resource| {
                    let decision = said.decision(resource)?;
                    Some(((*resource).to_owned(), Folded::signal(resource, &decision)))
                })
                .collect();
            assert_eq!(last, decisions);
        });
    }
}
