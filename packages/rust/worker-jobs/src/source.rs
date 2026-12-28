//! What a detection works from: the text of the job's resource, and how a
//! span of it is built into an annotation of that resource.
//!
//! Where a resource's text is to be had is its media type's to say
//! (`xynolog::media_types::text_source_of`). A text's is its own bytes, and a
//! span of it is anchored by its offsets. A PDF's is one of the resource's
//! files (`text`), which says where the words are on a page, and a span of it
//! is anchored there. Any other type has none.

use xynolog::annotations::annotation_of_span;
use xynolog::client::XynologClient;
use xynolog::errors::{SpanRefusal, XynologError};
use xynolog::media_types::{TextSource, text_source_of};
use xynolog::prelude::BrowseNamespace;
use xynolog::resources::primary_media_type;
use xynolog::service_texts::{
    worker_messages_errors_display_changed, worker_messages_errors_text_not_made,
    worker_messages_errors_text_not_yet, worker_messages_errors_unextractable,
};
use xynolog::types::{
    AnchoredText, AnchoredTextAbsentKind, AnchoredTextAnswer, Annotation, AnnotationBodies,
    ExtractionDeclinedReason, JobDeclinedReason, Motivation, ResourceDescriptor, ResourceId,
    TextSpan,
};

use crate::failure::{DeterministicJobError, PassingJobError, WorkError};
use crate::telemetry;
use crate::text_asked::TextAsked;
use crate::work::AtWork;

/// A resource's text, with whatever says where its words are.
enum Text {
    Plain(String),
    Pdf(AnchoredText),
}

impl Text {
    fn words(&self) -> &str {
        match self {
            Text::Plain(text) => text,
            Text::Pdf(anchored) => &anchored.text,
        }
    }
}

/// What a detection works from.
pub(crate) struct Source<'a> {
    text: Text,
    resource_id: &'a ResourceId,
}

impl Source<'_> {
    /// The text a model is asked about. A span's offsets are into it.
    pub(crate) fn text(&self) -> &str {
        self.text.words()
    }

    /// The annotation of `span`, with its body where its kind has one.
    pub(crate) fn annotation(
        &self,
        motivation: Motivation,
        span: &TextSpan,
        body: Option<AnnotationBodies>,
    ) -> Result<Annotation, SpanRefusal> {
        let resource_id = self.resource_id;
        match &self.text {
            Text::Plain(text) => annotation_of_span(text, span, resource_id, motivation, body),
            Text::Pdf(anchored) => {
                annotation_of_span(anchored, span, resource_id, motivation, body)
            }
        }
    }
}

/// What came of reading a resource.
enum Read {
    Text(Text),
    /// It has nothing to read, and nothing went wrong.
    Nothing(JobDeclinedReason),
    /// Its text is not made of its bytes, though it was by the description
    /// before this one.
    NotDerived,
    /// It has no text yet, and a worker is to make it one, or is making it.
    BeingMade,
    /// It has no text yet, and nobody is making it one. Why the job for it that
    /// ended last failed, where it did.
    NotMade(Option<String>),
    /// Its type is one nothing is read from.
    NoExtractor,
}

/// What a job does with its resource.
pub(crate) enum Reading<'a> {
    /// It works from this.
    Of(Source<'a>),
    /// It completes with this, why there is nothing to read.
    Nothing(JobDeclinedReason),
    /// It is let go of: the queue gives it out again once the resource's text
    /// is made.
    BeingMade,
}

/// What `job` works from, where `job` is the words a message calls it by, if
/// its resource has a text.
///
/// A resource that cannot be read fails the job. So does one with no text,
/// where no worker is to make it one, but a later attempt may find it, as it
/// may find what became of one that was given other content meanwhile. A type
/// with no text is as unreadable on every attempt, and nothing of it is read.
pub(crate) async fn read<'a, Model>(
    at: &AtWork<'_, Model>,
    resource_id: &'a ResourceId,
    job: &str,
) -> Result<Reading<'a>, WorkError> {
    let descriptor = described(at.client, resource_id).await?;
    let stated = primary_media_type(&descriptor);
    let named = stated.unwrap_or("unknown");
    let reading = text_of(at.client, resource_id, stated);
    let passing = |message| Err(WorkError::Passing(PassingJobError::new(message)));
    match telemetry::reading(at.kb, resource_id, named, reading).await? {
        Read::Text(text) if text.words().trim().is_empty() => {
            Ok(Reading::Nothing(JobDeclinedReason::Empty))
        }
        Read::Text(text) => Ok(Reading::Of(Source { text, resource_id })),
        Read::Nothing(reason) => Ok(Reading::Nothing(reason)),
        Read::BeingMade => Ok(Reading::BeingMade),
        Read::NoExtractor => Err(WorkError::Refused(DeterministicJobError::new(
            worker_messages_errors_unextractable(job, resource_id.as_str(), named),
        ))),
        Read::NotMade(None) => passing(worker_messages_errors_text_not_yet(
            job,
            resource_id.as_str(),
        )),
        Read::NotMade(Some(why)) => passing(worker_messages_errors_text_not_made(
            job,
            resource_id.as_str(),
            &why,
        )),
        Read::NotDerived => passing(worker_messages_errors_display_changed(
            job,
            resource_id.as_str(),
        )),
    }
}

/// What the record says of the resource now.
pub(crate) async fn described(
    client: &XynologClient,
    resource_id: &ResourceId,
) -> Result<ResourceDescriptor, XynologError> {
    let described = client.browse.resource(resource_id).fresh().await;
    described.map_err(|failure| {
        failure
            .downcast_ref::<XynologError>()
            .expect("a client's query fails with a XynologError")
            .clone()
    })
}

/// Why a job that wanted a PDF's text completes with none.
pub(crate) fn declined_as(reason: ExtractionDeclinedReason) -> JobDeclinedReason {
    match reason {
        ExtractionDeclinedReason::NoTextLayer => JobDeclinedReason::NoTextLayer,
        ExtractionDeclinedReason::Encrypted => JobDeclinedReason::Encrypted,
        ExtractionDeclinedReason::Corrupt => JobDeclinedReason::Corrupt,
        ExtractionDeclinedReason::TooLarge => JobDeclinedReason::TooLarge,
        ExtractionDeclinedReason::LanguageNotTaken => JobDeclinedReason::LanguageNotTaken,
    }
}

async fn text_of(
    client: &XynologClient,
    resource_id: &ResourceId,
    media_type: Option<&str>,
) -> Result<Read, XynologError> {
    let source = media_type.map_or(TextSource::None, text_source_of);
    match source {
        TextSource::None => Ok(Read::NoExtractor),
        TextSource::Decode => {
            let text = client.browse.resource_content(resource_id).await?;
            Ok(Read::Text(Text::Plain(text)))
        }
        TextSource::Derived => match derived(client, resource_id).await? {
            Ok(read) => Ok(read),
            Err(NotYet) => {
                let asked = TextAsked::of(client, resource_id).await?;
                if asked.is_open {
                    return Ok(Read::BeingMade);
                }
                // It may have been made while the queue was asked.
                let read = derived(client, resource_id).await?;
                Ok(read.unwrap_or(Read::NotMade(asked.failed)))
            }
        },
    }
}

/// A resource has no text of the bytes it has now.
struct NotYet;

/// The text that was made of a resource's bytes, or why there is none.
async fn derived(
    client: &XynologClient,
    resource_id: &ResourceId,
) -> Result<Result<Read, NotYet>, XynologError> {
    let answer = client.browse.resource_anchored_text(resource_id).await?;
    Ok(Ok(match answer {
        AnchoredTextAnswer::ExtractedText(extracted) => Read::Text(Text::Pdf(AnchoredText {
            text: extracted.text,
            items: extracted.items,
        })),
        AnchoredTextAnswer::ExtractionDeclined(extraction) => {
            Read::Nothing(declined_as(extraction.declined))
        }
        AnchoredTextAnswer::AnchoredTextAbsent(absent) => match absent.kind {
            AnchoredTextAbsentKind::NoMap => Read::NotDerived,
            AnchoredTextAbsentKind::NotYet => return Ok(Err(NotYet)),
        },
    }))
}
