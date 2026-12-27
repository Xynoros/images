//! The anchored texts of a resource. Each is the text of one content its display
//! has had, with the place of each word, or a decline that says why there is
//! none. A worker reads one for a job, a person may send one of their own, and
//! either is one of the resource's files, at a place the Archivist chooses.

use crate::archivist::{Archivist, Refusal, display, read_as, text};
use crate::commands::{Cited, Uncited};
use crate::content::{canonical, checksum};
use crate::representations::record_added;
use axum::body::Bytes;
use serde_json::{Value, json};
use xynolog::anchored_text::unpack_anchored_text;
use xynolog::media_types::derives_text_of;
use xynolog::roles::XYNOLOG_WORKER_ROLE;
use xynolog::service_texts::{
    archivist_layout_chosen_files_anchored_text_path,
    archivist_messages_http_representation_text_not_derived,
    archivist_messages_http_representation_text_not_the_holder,
    archivist_messages_http_representation_text_of_another_job,
    archivist_messages_http_representation_text_of_other_content,
    archivist_messages_http_representation_text_replaced,
    archivist_messages_http_representation_text_unassigned,
    archivist_messages_http_representation_text_uncited,
};
use xynolog::types::{
    AnchoredTextFieldsFormat, Instrument, JobId, OneOrMoreUris, Representation,
    RepresentationAddedPayload, RepresentationRel,
};
use xynolog_archivist_record::Object;
use xynolog_archivist_record::shard::shard_path;
use xynolog_archivist_record::view::{Contents, changes_files};

/// The media type of an anchored text, which no other file has.
const MEDIA_TYPE: AnchoredTextFieldsFormat =
    AnchoredTextFieldsFormat::ApplicationVndXynologAnchoredTextPlusJson;

/// The schema its bytes are of, by its id.
const SCHEMA: &str = "https://xynolog.org/protocol/PageAnchoredText.json";

/// Whether `base`, a media type without its parameters, is an anchored text's.
pub fn is_its_media_type(base: &str) -> bool {
    base == MEDIA_TYPE.as_str()
}

/// An anchored text somebody sent, and what they say of it.
pub struct SentText {
    pub bytes: Bytes,
    /// The checksum of the content it was read from.
    pub content_checksum: String,
    /// The checksum of the text it is to take the place of.
    pub replaces: Option<String>,
    /// The job it was read for.
    pub job_id: Option<JobId>,
    pub language: Option<String>,
    /// What it was made with.
    pub instrument: Option<Vec<Instrument>>,
}

/// Why an anchored text is not added, each but the last in the words of its
/// refusal.
#[derive(Debug)]
pub enum NotAdded {
    /// The job it cites is not one its sender may give this resource a text for.
    Forbidden(String),
    /// It is no anchored text, or none of this resource.
    Unfit(String),
    /// Its content has another than the one it is to take the place of.
    Replaced(String),
    /// It could not be stored or recorded.
    Failed(Refusal),
}

impl<E: Into<Refusal>> From<E> for NotAdded {
    fn from(error: E) -> NotAdded {
        NotAdded::Failed(error.into())
    }
}

impl SentText {
    /// Whether `held`, the text its content has, is this one, sent by `user`
    /// before.
    fn is(&self, held: &Object, checksum: &str, user: &str) -> bool {
        text(held, "checksum") == Some(checksum)
            && text(held, "language") == self.language.as_deref()
            && held.get("generator").and_then(|by| by.get("@id")) == Some(&json!(user))
            && canonical(json!(held.get("instrument"))) == canonical(json!(self.instrument))
    }
}

/// What the log of `resource_id` says of the contents its display has had, and of
/// the job `job_id`: read together, since the log may be long.
fn read_from_the_log(
    archivist: &Archivist,
    resource_id: &str,
    job_id: Option<&JobId>,
) -> Result<(Contents, Cited), Refusal> {
    archivist.events(resource_id, |events| {
        let mut files = Vec::new();
        let mut cited = Cited::default();
        for event in events {
            let event = event?;
            if changes_files(&event) {
                files.push(event.clone());
            }
            if let Some(job_id) = job_id {
                cited.is_assigned_by(event, job_id);
            }
        }
        Ok((Contents::of(files), cited))
    })
}

/// Refuse a text that `user` sent for the job `job_id`, unless the job is theirs
/// and is one that gives `resource_id` its text.
fn refuse_another_job(
    cited: &Cited,
    resource_id: &str,
    job_id: &str,
    user: &str,
) -> Result<(), NotAdded> {
    match cited.requester(resource_id, job_id, user) {
        Ok(_) if cited.may_give_a_text() => Ok(()),
        Ok(_) => Err(NotAdded::Forbidden(
            archivist_messages_http_representation_text_of_another_job(job_id),
        )),
        Err(Uncited::Unassigned) => Err(NotAdded::Forbidden(
            archivist_messages_http_representation_text_unassigned(resource_id, job_id),
        )),
        Err(Uncited::HeldBy(holder)) => Err(NotAdded::Forbidden(
            archivist_messages_http_representation_text_not_the_holder(job_id, &holder, user),
        )),
        Err(Uncited::Unsaid(why)) => Err(why.into()),
    }
}

/// Give a content of `resource_id`, whose view is `view`, the text that `user`
/// sent, who holds `roles`, and answer it as a view shows it. Sent again, it is
/// stored where it is not there as it was, and nothing is recorded twice. The
/// caller holds the resource since before the view was read, and shares the
/// working tree's files.
pub async fn add(
    archivist: &Archivist,
    user: &str,
    roles: &[String],
    resource_id: &str,
    view: Object,
    sent: SentText,
) -> Result<Representation, NotAdded> {
    let shown_as = display(&view).and_then(|shown| text(shown, "mediaType"));
    let shown_as = shown_as.map(str::to_owned);
    // The view may be large, and so may what is read next.
    drop(view);

    let job_id = sent.job_id.as_ref();
    if job_id.is_none() && roles.iter().any(|role| role == XYNOLOG_WORKER_ROLE) {
        return Err(NotAdded::Forbidden(
            archivist_messages_http_representation_text_uncited(),
        ));
    }
    let (contents, cited) = read_from_the_log(archivist, resource_id, job_id)?;
    if let Some(job_id) = job_id {
        refuse_another_job(&cited, resource_id, job_id, user)?;
    }
    let checksum = tokio::task::block_in_place(|| {
        unpack_anchored_text(&sent.bytes).map_err(|why| NotAdded::Unfit(why.message))?;
        Ok::<_, NotAdded>(checksum(&sent.bytes))
    })?;
    if !shown_as.as_deref().is_some_and(derives_text_of) {
        return Err(NotAdded::Unfit(
            archivist_messages_http_representation_text_not_derived(
                shown_as.as_deref().unwrap_or("no display"),
            ),
        ));
    }
    if !contents.had(&sent.content_checksum) {
        return Err(NotAdded::Unfit(
            archivist_messages_http_representation_text_of_other_content(),
        ));
    }

    let held = contents.text_of(&sent.content_checksum);
    if let Some(held) = held
        && sent.is(held, &checksum, user)
    {
        let uri = text(held, "storageUri").ok_or("a recorded anchored text is at no place")?;
        archivist.content.keep(uri, &sent.bytes, &checksum).await?;
        return Ok(read_as(
            Value::Object(held.clone()),
            "a recorded representation",
        )?);
    }
    let held = held.and_then(|held| text(held, "checksum"));
    if held != sent.replaces.as_deref() {
        return Err(NotAdded::Replaced(
            archivist_messages_http_representation_text_replaced(held.unwrap_or("none")),
        ));
    }

    let path = archivist_layout_chosen_files_anchored_text_path(
        &shard_path(resource_id),
        resource_id,
        &sent.content_checksum,
    );
    let uri = format!("file://{path}");
    archivist.content.keep(&uri, &sent.bytes, &checksum).await?;
    let representation = Representation {
        checksum: Some(checksum),
        byte_size: Some(sent.bytes.len() as u64),
        rel: Some(RepresentationRel::AnchoredText),
        content_checksum: Some(sent.content_checksum),
        language: sent.language,
        storage_uri: Some(uri),
        conforms_to: Some(OneOrMoreUris::Text(SCHEMA.to_owned())),
        ..Representation::new(MEDIA_TYPE.as_str())
    };
    let payload = RepresentationAddedPayload {
        representation,
        job_id: sent.job_id,
    };
    let instrument = sent.instrument.as_deref();
    Ok(record_added(
        archivist,
        user,
        resource_id,
        instrument,
        &payload,
    )?)
}

#[cfg(test)]
mod tests {
    use super::SCHEMA;
    use std::path::Path;
    use xynolog::anchored_text::unpack_anchored_text;
    use xynolog::service_texts::archivist_messages_http_representation_not_an_anchored_text;
    use xynolog_protocol_data::schema;

    #[test]
    fn what_a_text_s_bytes_are_said_to_be_is_a_schema_of_protocol_s() {
        let protocol = Path::new(env!("CARGO_MANIFEST_DIR")).join("../protocol");
        let stated = schema(&protocol, SCHEMA).expect("the schema is read");
        assert_eq!(stated["$id"], SCHEMA);
    }

    /// The SDK says why bytes are no anchored text, to whoever reads one. The
    /// Archivist answers whoever sends one with those words.
    #[test]
    fn why_a_file_is_no_anchored_text_is_said_in_the_table_s_words() {
        let why = unpack_anchored_text(b"no JSON").expect_err("it is refused");
        let said = archivist_messages_http_representation_not_an_anchored_text("");
        let (why, said) = (why.message, said.as_str());
        assert!(why.strip_prefix(said).is_some_and(|why| !why.is_empty()));
    }
}
