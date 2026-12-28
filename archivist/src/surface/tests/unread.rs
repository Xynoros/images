//! What is answered when something the Archivist keeps cannot be read: a line of
//! the log that is no event, a view, a directory of views, the content.

use super::{Kb, PERSON, PICTURE, PLACE, addition, by_hand, object, upload};
use crate::jobs::testing::{stands, taken};
use crate::surface::{added, content_of, recorded};
use crate::{browse, bus};
use axum::http::{HeaderMap, StatusCode};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::os::unix::fs::symlink;
use std::path::Path;
use xynolog::bus::operation;
use xynolog::channels::{
    BrowseAnnotationHistoryRequested, BrowseAnnotationRequested, BrowseDirectoryRequested,
    BrowseEventsRequested, BrowseResourcesRequested, Channel, MarkAdded, MarkCommit,
    YieldCloneTokenRequested, YieldCreate,
};
use xynolog::service_texts::{
    archivist_layout_event_file_name, archivist_messages_refusals_clone_content_not_found,
};
use xynolog_core::streams::StreamName;
use xynolog_logging::testing::{logged_by, logging};

const SOFTWARE: &str = "did:web:kb.example:agents:xynolog-worker";
const SHOWN: &str = "file://a.png";

/// What `kb` answers `command` on `channel` with: its result, or its failure.
pub(super) async fn asked(kb: &Kb, channel: &str, command: Value) -> Result<Value, Value> {
    let reply = bus::handle(&kb.archivist, channel, &object(command)).await;
    let reply = reply.expect("the command is answered");
    match reply.channel == operation(channel).expect("it is an operation").result {
        true => Ok(reply.payload),
        false => Err(reply.payload),
    }
}

pub(super) fn annotation(id: &str, resource: &str) -> Value {
    json!({
        "@context": "http://www.w3.org/ns/anno.jsonld",
        "type": "Annotation",
        "id": id,
        "motivation": "tagging",
        "target": { "source": resource },
        "created": "2026-01-01T00:00:00.000Z",
        "body": [{ "type": "TextualBody", "value": "Animal", "purpose": "tagging" }],
    })
}

/// A resource with an annotation, `ann-1`, on it.
async fn annotated(kb: &Kb) -> String {
    let resource = kb.resource(SHOWN, PICTURE).await;
    let batch = json!({
        "_userId": PERSON,
        "resourceId": resource,
        "annotations": [annotation("ann-1", &resource)],
    });
    asked(kb, MarkCommit::NAME, batch).await.expect("committed");
    resource
}

/// Put a link to itself where `path` is: it cannot be read, whoever asks.
fn unreadable(path: &Path) {
    let _ = std::fs::remove_file(path);
    let _ = std::fs::remove_dir_all(path);
    symlink(path, path).expect("a link to itself is made");
}

/// Each line is the resource's annotation event without one of the members an
/// event has. Every reader passes over it, as over a line that is not JSON.
#[test]
fn a_line_that_lacks_a_member_of_an_event_is_passed_over_by_every_reader() {
    by_hand(async {
        let kb = Kb::new();
        let resource = annotated(&kb).await;
        let does = json!({ "jobType": "mark" });
        let attempt = taken(&kb.archivist, &resource, "job-1", SOFTWARE, does).await;
        let events = || kb.events_of(&resource);
        let recorded = events();
        assert_eq!(recorded.len(), 3);

        let mut lines = String::from("\n");
        for event in &recorded {
            for member in [
                "type",
                "payload",
                "metadata",
                "userId",
                "id",
                "timestamp",
                "version",
            ] {
                let mut line = event.clone();
                line.shift_remove(member).expect("an event has it");
                lines.push_str(&format!("{}\n", Value::Object(line)));
            }
            for (member, otherwise) in [("payload", json!("ann-1")), ("metadata", json!({}))] {
                let mut line = event.clone();
                line.insert(member.to_owned(), otherwise);
                lines.push_str(&format!("{}\n", Value::Object(line)));
            }
        }
        let stream = StreamName::Resource(resource.parse().expect("it is a resource's id"));
        let file = kb.archivist.record().log.stream_dir(&stream);
        let file = file.join(archivist_layout_event_file_name(1));
        let held = std::fs::read_to_string(&file).expect("its log is read");
        std::fs::write(&file, held + &lines).expect("the lines are written");

        let of_it = json!({ "resourceId": resource, "annotationId": "ann-1" });
        let history = asked(&kb, BrowseAnnotationHistoryRequested::NAME, of_it).await;
        let history = history.expect("its history is answered");
        assert_eq!(history["response"]["total"], json!(1));
        let all = asked(
            &kb,
            BrowseEventsRequested::NAME,
            json!({ "resourceId": resource }),
        )
        .await;
        assert_eq!(
            all.expect("its events are answered")["response"]["total"],
            json!(3)
        );
        let job = stands(&kb.archivist, &resource, "job-1").await;
        assert_eq!(job["count"], json!(1));
        let by_job = json!({
            "_userId": SOFTWARE,
            "resourceId": resource,
            "jobId": "job-1",
            "attempt": attempt,
            "annotations": [annotation("ann-2", &resource)],
        });
        asked(&kb, MarkCommit::NAME, by_job)
            .await
            .expect("committed");
        assert_eq!(events()[..3], recorded);
        assert_eq!(events().len(), 4);
        let (page, last) = kb.archivist.events_from(&stream, 1, 100).expect("a page");
        assert_eq!((page.len(), last), (4, 4));
    });
}

/// What is done to a view's file.
type Breaking<'a> = &'a dyn Fn(&Path);

/// The log says what the view would. Whatever is in the view's place, a read is
/// answered from it, and the next event writes the view again.
#[test]
fn a_view_that_cannot_be_read_is_answered_as_the_log_has_it() {
    logging();
    let written = |text: &'static str| {
        move |path: &Path| std::fs::write(path, text).expect("the view is written over")
    };
    let breakings: [(&str, Breaking); 6] = [
        ("cut short", &written("{ \"resource\": {")),
        ("not an object", &written("[]")),
        ("an object that is no view", &written("{}")),
        (
            "a view with no annotations",
            &written("{ \"resource\": {} }"),
        ),
        ("unreadable", &unreadable),
        ("gone", &|path| {
            std::fs::remove_file(path).expect("the view is removed")
        }),
    ];
    for (what, breaking) in breakings {
        by_hand(async {
            let kb = Kb::new();
            let resource = annotated(&kb).await;
            let path = kb.archivist.record().views.path(&resource).expect("a path");
            let whole = std::fs::read_to_string(&path).expect("the view is read");
            breaking(&path);

            let read = content_of(&kb.archivist, &resource, None, &HeaderMap::new()).await;
            assert_eq!(read.status(), StatusCode::OK, "{what}: its content");
            let held = browse::resource_annotations(&kb.archivist, &resource);
            let held = held.expect("they are read").map(|held| held.total);
            assert_eq!(held, Some(1), "{what}: its annotations");
            let of_it = json!({ "resourceId": resource, "annotationId": "ann-1" });
            let found = asked(&kb, BrowseAnnotationRequested::NAME, of_it).await;
            found.unwrap_or_else(|why| panic!("{what}: its annotation: {why}"));
            let token = json!({ "resourceId": resource });
            let token = asked(&kb, YieldCloneTokenRequested::NAME, token).await;
            token.unwrap_or_else(|why| panic!("{what}: a token: {why}"));
            if what != "gone" {
                let all = asked(&kb, BrowseResourcesRequested::NAME, json!({})).await;
                let all = all.expect("the resources are listed");
                assert_eq!(all["response"]["total"], json!(1), "{what}: the resources");
                let listed =
                    asked(&kb, BrowseDirectoryRequested::NAME, json!({ "path": "" })).await;
                let listed = listed.expect("the directory is listed");
                let entries = listed["response"]["entries"].as_array().expect("a list");
                let shown = entries.iter().find(|entry| entry["name"] == "a.png");
                assert_eq!(
                    shown.expect("it is listed")["tracked"],
                    json!(true),
                    "{what}"
                );
            }

            // Sent again, the batch adds what is not there: nothing.
            let batch = json!({
                "_userId": PERSON,
                "resourceId": resource,
                "annotations": [annotation("ann-1", &resource)],
            });
            asked(&kb, MarkCommit::NAME, batch)
                .await
                .expect("committed");
            let events = kb.events_of(&resource);
            assert_eq!(events.len(), 2, "{what}: the events");

            let answer = added(&kb.archivist, &resource, addition(PLACE)).await;
            assert_eq!(answer.status(), StatusCode::OK, "{what}: a file added");
            assert_eq!(kb.held(&resource), [SHOWN, PLACE], "{what}");
            let written = std::fs::read_to_string(&path).expect("the view is written again");
            assert!(written.len() > whole.len(), "{what}: the view written");
        });
    }
}

/// Its log may be read again later, and then says that the file is its own.
#[test]
fn a_resource_whose_log_cannot_be_read_keeps_its_file_and_its_place() {
    by_hand(async {
        let kb = Kb::new();
        let resource = annotated(&kb).await;
        let stream = StreamName::Resource(resource.parse().expect("it is a resource's id"));
        let log = kb.archivist.record().log.stream_dir(&stream);
        unreadable(&log.join(archivist_layout_event_file_name(1)));
        let rebuilt = kb
            .archivist
            .record()
            .rebuild()
            .expect("the rest is rebuilt");
        assert_eq!(rebuilt.unread.failed.len(), 1);

        let root = json!({ "path": "" });
        let listed = asked(&kb, BrowseDirectoryRequested::NAME, root).await;
        let listed = listed.expect("the directory is listed");
        let entries = listed["response"]["entries"].as_array().expect("a list");
        let shown = entries.iter().find(|entry| entry["name"] == "a.png");
        let shown = shown.expect("it is listed");
        assert_eq!(shown["tracked"], json!(true));
        assert_eq!(shown["resourceId"], json!(resource));
        assert_eq!(shown["annotationCount"], json!(1));

        std::fs::remove_file(kb.path(SHOWN)).expect("the file is removed");
        let fields = [("storageUri", SHOWN), ("format", "image/png")];
        let another = upload("another", &fields, PICTURE, &[]);
        let answer = recorded(&kb.archivist, another).await;
        assert_eq!(answer.status(), StatusCode::CONFLICT);
        assert!(!kb.path(SHOWN).exists());
    });
}

/// The rest of its log cannot be read. What is answered without it is answered,
/// and what hangs on it is refused, and records nothing.
#[test]
fn a_request_reads_of_a_log_what_it_needs_and_no_more() {
    by_hand(async {
        let kb = Kb::new();
        let resource = annotated(&kb).await;
        let does = json!({ "jobType": "mark" });
        let attempt = taken(&kb.archivist, &resource, "job-1", SOFTWARE, does).await;
        let does = json!({ "jobType": "yield", "yields": "resource" });
        let making = taken(&kb.archivist, &resource, "job-2", SOFTWARE, does).await;
        let stream = StreamName::Resource(resource.parse().expect("it is a resource's id"));
        let log = kb.archivist.record().log.stream_dir(&stream);
        unreadable(&log.join(archivist_layout_event_file_name(2)));

        let events = async |asked_for: Value| {
            let mut request = json!({ "resourceId": resource });
            let request = request.as_object_mut().expect("it is an object");
            request.extend(object(asked_for));
            let answer = asked(&kb, BrowseEventsRequested::NAME, json!(request)).await;
            answer.map(|answer| answer["response"]["total"].clone())
        };
        assert_eq!(events(json!({ "limit": 1 })).await, Ok(json!(1)));
        assert_eq!(events(json!({ "limit": 2 })).await, Ok(json!(2)));
        let of_a_type = json!({ "limit": 1, "type": MarkAdded::NAME });
        assert_eq!(events(of_a_type).await, Ok(json!(1)));
        for all in [json!({}), json!({ "limit": 5 }), json!({ "limit": 0 })] {
            assert!(events(all.clone()).await.is_err(), "{all}");
        }
        let summary = SHOWN.to_owned() + ".md";
        std::fs::write(kb.path(&summary), "Short.").expect("the file is written");
        let of_the_job = json!({
            "_userId": SOFTWARE,
            "name": "A summary",
            "storageUri": summary,
            "format": "text/markdown",
            "jobId": "job-2",
            "attempt": making,
            "generatedFrom": { "resourceId": resource },
        });
        let made = asked(&kb, YieldCreate::NAME, of_the_job).await;
        assert!(made.is_err(), "{made:?}");
        let again = [("storageUri", SHOWN), ("format", "image/png")];
        let again = recorded(&kb.archivist, upload(SHOWN, &again, PICTURE, &[])).await;
        assert_eq!(again.status(), StatusCode::OK);

        let of_it = json!({ "resourceId": resource, "annotationId": "ann-1" });
        let history = asked(&kb, BrowseAnnotationHistoryRequested::NAME, of_it).await;
        assert!(history.is_err(), "{history:?}");
        let by_job = json!({
            "_userId": SOFTWARE,
            "resourceId": resource,
            "jobId": "job-1",
            "attempt": attempt,
            "annotations": [annotation("ann-2", &resource)],
        });
        let batch = asked(&kb, MarkCommit::NAME, by_job).await;
        assert!(batch.is_err(), "{batch:?}");
        std::fs::remove_file(log.join(archivist_layout_event_file_name(2))).expect("removed");
        assert_eq!(kb.events_of(&resource).len(), 4);
        assert_eq!(kb.archivist.streams().expect("they are listed").len(), 1);
    });
}

/// A list that lacks what could not be read would say that it is not there.
#[test]
fn views_that_cannot_be_listed_are_no_empty_list() {
    logging();
    by_hand(async {
        let kb = Kb::new();
        let resource = annotated(&kb).await;
        let view = kb.archivist.record().views.path(&resource).expect("a path");
        let shard = view.parent().expect("a view is in a shard").to_path_buf();
        unreadable(&shard);
        for (channel, command) in [
            (BrowseResourcesRequested::NAME, json!({})),
            (BrowseDirectoryRequested::NAME, json!({ "path": "" })),
        ] {
            let answer = asked(&kb, channel, command).await;
            assert!(answer.is_err(), "{channel}: {answer:?}");
        }
    });
}

/// Each view of the five that are there and cannot be read, and each of the two
/// lists that cannot be made.
#[test]
fn what_cannot_be_read_is_logged_by_its_path() {
    let errors = |test: &str| -> Vec<String> {
        let lines = logged_by(&format!("surface::tests::unread::{test}"));
        let errors = lines.iter().filter(|line| line["level"] == "error");
        errors
            .map(|line| line["error"].as_str().expect("it says why").to_owned())
            .collect()
    };
    let views = errors("a_view_that_cannot_be_read_is_answered_as_the_log_has_it");
    let paths: BTreeSet<&str> = views
        .iter()
        .map(|why| why.split(".json").next().expect("it names a file"))
        .collect();
    assert_eq!(paths.len(), 5, "{views:?}");
    let lists = errors("views_that_cannot_be_listed_are_no_empty_list");
    assert_eq!(lists.len(), 2, "{lists:?}");
    assert!(
        lists.iter().all(|why| why.contains("/resources/")),
        "{lists:?}"
    );
}

/// Nobody can say of a file that cannot be looked at that it is not there.
#[test]
fn content_that_cannot_be_looked_at_is_not_said_to_be_gone() {
    by_hand(async {
        let kb = Kb::new();
        let resource = kb.resource(SHOWN, PICTURE).await;
        let asks = json!({ "resourceId": resource });
        let gone = archivist_messages_refusals_clone_content_not_found();
        unreadable(&kb.path(SHOWN));
        let refused = asked(&kb, YieldCloneTokenRequested::NAME, asks.clone()).await;
        let refused = refused.expect_err("no token");
        assert_ne!(refused["message"], json!(gone));
        std::fs::remove_file(kb.path(SHOWN)).expect("the link is removed");
        let refused = asked(&kb, YieldCloneTokenRequested::NAME, asks).await;
        assert_eq!(refused.expect_err("no token")["message"], json!(gone));
    });
}
