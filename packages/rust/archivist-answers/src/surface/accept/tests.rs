use super::{Chosen, chosen};
use axum::http::{HeaderMap, HeaderValue, header};
use serde_json::{Value, json};
use std::path::Path;
use xynolog_archivist_record::Object;
use xynolog_protocol_data::{ArchivistAcceptCasesAnswer as Answer, archivist_accept_cases};

/// The view of a resource that holds these files.
fn holding(files: impl IntoIterator<Item = Value>) -> Object {
    let files: Value = files.into_iter().collect();
    Object::from_iter([("resource".to_owned(), json!({ "representations": files }))])
}

fn asking(lines: &[impl AsRef<str>]) -> HeaderMap {
    let lines = lines.iter().map(|line| {
        let line = HeaderValue::from_str(line.as_ref()).expect("a header's line");
        (header::ACCEPT, line)
    });
    lines.collect()
}

/// What a read is given, as Protocol's table writes it: a file is told by the
/// name it is stored under.
fn given(view: &Object, headers: &HeaderMap) -> Value {
    match chosen(view, headers).expect("each file has a role") {
        Chosen::Representation(held) => json!({ "given": held["storageUri"] }),
        Chosen::Description => json!({ "described": true }),
        Chosen::NotAcceptable(code) => json!({ "refused": code }),
        Chosen::NoContent => json!("no content"),
    }
}

#[test]
fn what_a_read_is_given_is_the_table_s() {
    let protocol = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../protocol");
    let table = archivist_accept_cases(&protocol).expect("the table is read as its type");
    assert!(table.cases.len() >= 40, "it has {}", table.cases.len());
    for case in table.cases {
        let view = holding(case.representations.iter().map(|held| {
            json!({ "rel": held.rel, "mediaType": held.media_type, "storageUri": held.name })
        }));
        let answer: Value = match &case.answer {
            Answer::Given(file) => json!(file),
            Answer::Described(described) => json!(described),
            Answer::Refused(refused) => json!(refused),
        };
        assert_eq!(given(&view, &asking(&case.accept)), answer, "{}", case.why);
    }
}

#[test]
fn a_resource_with_no_display_that_is_stored_has_no_content_whatever_else_it_holds() {
    let source = json!({ "rel": "source", "mediaType": "text/plain", "storageUri": "its source" });
    let elsewhere = json!({ "rel": "display", "mediaType": "text/plain" });
    for files in [vec![], vec![source.clone()], vec![source, elsewhere]] {
        let view = holding(files);
        for accept in ["*/*", "text/plain", "image/png", "application/ld+json;q=0"] {
            assert_eq!(given(&view, &asking(&[accept])), "no content", "{accept}");
        }
        for accept in [
            "application/ld+json",
            "text/plain, application/ld+json;q=0.1",
        ] {
            let described = json!({ "described": true });
            assert_eq!(given(&view, &asking(&[accept])), described, "{accept}");
        }
    }
}
