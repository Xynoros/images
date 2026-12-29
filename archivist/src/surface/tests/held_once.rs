//! What a request holds of a resource with many annotations: its view, and that
//! once.

use super::anchored_text::{of, saying};
use super::unread::{annotation, asked};
use super::{Kb, PDF, PERSON, PICTURE, PLACE, addition, by_hand, sent as upload_sent, upload_of};
use crate::surface::{added, recorded};
use crate::{browse, content};
use axum::http::StatusCode;
use axum::response::Response;
use serde_json::{Value, json};
use tikv_jemalloc_ctl::{Access, AsName};
use xynolog::channels::{
    BrowseAnnotationHistoryRequested, BrowseAnnotationRequested, Channel, MarkCommit,
    MarkCreateRequest, MarkDelete, YieldCloneCreate, YieldUpdate,
};

const MANY: usize = 3000;
const SHOWN: &str = "file://a.pdf";

/// The most memory, in bytes, that a thread held at one time which did nothing
/// but `asked`.
fn most_held(asked: impl Future<Output = ()> + Send) -> u64 {
    std::thread::scope(|scope| {
        let thread = scope.spawn(|| {
            by_hand(asked);
            "thread.peak.read\0".name().read().expect("it is known")
        });
        thread.join().expect("it is answered")
    })
}

#[test]
fn a_request_holds_the_view_of_its_resource_once() {
    let kb = Kb::new();
    let mut resource = String::new();
    by_hand(async {
        resource = kb.shown_as(PDF, SHOWN, PICTURE).await;
        let many = (0..MANY).map(|number| annotation(&format!("ann-{number}"), &resource));
        let many: Vec<_> = many.collect();
        let batch = json!({ "_userId": PERSON, "resourceId": resource, "annotations": many });
        asked(&kb, MarkCommit::NAME, batch)
            .await
            .expect("they are recorded");
    });
    let request = |channel: &'static str, further: Value| {
        let mut request = json!({ "_userId": PERSON, "resourceId": resource });
        let members = request.as_object_mut().expect("it is an object");
        members.extend(further.as_object().expect("so is this").clone());
        let kb = &kb;
        most_held(async move {
            asked(kb, channel, request).await.expect(channel);
        })
    };
    let no_more_than = |alone: u64, held: &[(&str, u64)]| {
        for (what, most) in held {
            assert!(*most < alone + alone / 10, "{what}: {most}, not {alone}");
        }
    };

    let view_alone = most_held(async {
        let view = kb.archivist.held_view(&resource).expect("it is read");
        assert!(view.is_some());
    });
    let annotations = most_held(async {
        let read = browse::resource_annotations(&kb.archivist, &resource).expect("they are read");
        assert_eq!(read.map(|read| read.annotations.len()), Some(MANY));
    });
    let graph = most_held(async {
        let view = kb.archivist.held_view(&resource).expect("it is read");
        let read = browse::resource_graph(&kb.archivist, view.expect("it is there"));
        assert_eq!(read.expect("it is described").annotations.len(), MANY);
    });
    let one = json!({ "annotationId": format!("ann-{}", MANY / 2) });
    no_more_than(
        view_alone,
        &[
            ("its annotations", annotations),
            ("it and its annotations", graph),
            (
                "one annotation",
                request(BrowseAnnotationRequested::NAME, one.clone()),
            ),
            (
                "one annotation's history",
                request(BrowseAnnotationHistoryRequested::NAME, one.clone()),
            ),
        ],
    );

    // It looks at no view before it records.
    let recorded_alone = request(MarkDelete::NAME, one);
    let batch = json!({ "annotations": [annotation("ann-further", &resource)] });
    let made = json!({ "request": {
        "motivation": "tagging",
        "target": { "source": resource },
        "body": [{ "type": "TextualBody", "value": "Animal", "purpose": "tagging" }],
    } });
    let bytes = json!({ "storageUri": SHOWN, "byteSize": PICTURE.len() });
    let sent = |answer: Response| assert_eq!(answer.status(), StatusCode::OK);
    let file_added = most_held(async {
        sent(added(&kb.archivist, &resource, addition(PLACE)).await);
    });
    let add_text = || {
        let content = content::checksum(PICTURE);
        let text = upload_sent("a text", &of(&content, &[]), &[("file", &saying("A"))]);
        most_held(async {
            sent(added(&kb.archivist, &resource, text).await);
        })
    };
    let text_added = add_text();
    let text_sent_again = add_text();
    // Sent before with no further file, as it stood when it was cut short.
    let sent_again = most_held(async {
        let fields = [("storageUri", SHOWN), ("format", PDF)];
        let further: (&str, &[u8]) = ("file://further.drawing", b"another file");
        let further = upload_of(SHOWN, &fields, PICTURE, &[further]);
        sent(recorded(&kb.archivist, further).await);
    });
    let mut token = String::new();
    by_hand(async { token = kb.token(&resource).await });
    std::fs::write(kb.path("file://copy.png"), PICTURE).expect("the file is written");
    let copy = json!({
        "token": token,
        "name": "A copy",
        "format": "image/png",
        "storageUri": "file://copy.png",
        "contentChecksum": content::checksum(PICTURE),
        "byteSize": PICTURE.len(),
        "archiveOriginal": true,
    });
    no_more_than(
        recorded_alone,
        &[
            ("a batch", request(MarkCommit::NAME, batch)),
            ("an annotation made", request(MarkCreateRequest::NAME, made)),
            ("new bytes", request(YieldUpdate::NAME, bytes)),
            ("a file added", file_added),
            ("its text added", text_added),
            ("its text sent again", text_sent_again),
            ("an upload sent again", sent_again),
            (
                "a copy that archives it",
                request(YieldCloneCreate::NAME, copy),
            ),
        ],
    );
    let view = kb.archivist.held_view(&resource).expect("it is read");
    assert_eq!(view.expect("it is there")["resource"]["archived"], true);
    assert_eq!(kb.held(&resource).len(), 4, "each file was recorded");
}
