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
    worker_messages_errors_display_changed, worker_messages_errors_text_not_yet,
    worker_messages_errors_unextractable,
};
use xynolog::types::{
    AnchoredText, AnchoredTextAbsentKind, AnchoredTextAnswer, Annotation, AnnotationBodies,
    ExtractionDeclinedReason, JobDeclinedReason, Motivation, ResourceDescriptor, ResourceId,
    TextSpan,
};

use crate::failure::{DeterministicJobError, PassingJobError, WorkError};
use crate::telemetry;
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
    /// It has no text to take.
    Absent(AnchoredTextAbsentKind),
    /// Its type is one nothing is read from.
    NoExtractor,
}

/// What `job` works from, where `job` is the words a message calls it by, or
/// why its resource has nothing to read: an answer the job completes with.
///
/// A resource that cannot be read fails the job. One whose text nobody has
/// made is asked about once, and a later attempt may find it, as it may find
/// what became of one that was given other content meanwhile. A type with no
/// text is as unreadable on every attempt, and nothing of it is read.
pub(crate) async fn read<'a, Model>(
    at: &AtWork<'_, Model>,
    resource_id: &'a ResourceId,
    job: &str,
) -> Result<Result<Source<'a>, JobDeclinedReason>, WorkError> {
    let descriptor = described(at.client, resource_id).await?;
    let stated = primary_media_type(&descriptor);
    let named = stated.unwrap_or("unknown");
    let reading = text_of(at.client, resource_id, stated);
    let passing = |message| Err(WorkError::Passing(PassingJobError::new(message)));
    match telemetry::reading(at.kb, resource_id, named, reading).await? {
        Read::Text(text) if text.words().trim().is_empty() => Ok(Err(JobDeclinedReason::Empty)),
        Read::Text(text) => Ok(Ok(Source { text, resource_id })),
        Read::Nothing(reason) => Ok(Err(reason)),
        Read::NoExtractor => Err(WorkError::Refused(DeterministicJobError::new(
            worker_messages_errors_unextractable(job, resource_id.as_str(), named),
        ))),
        Read::Absent(AnchoredTextAbsentKind::NotYet) => passing(
            worker_messages_errors_text_not_yet(job, resource_id.as_str()),
        ),
        // By the description before this one it was a PDF.
        Read::Absent(AnchoredTextAbsentKind::NoMap) => passing(
            worker_messages_errors_display_changed(job, resource_id.as_str()),
        ),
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
        TextSource::Derived => {
            let answer = client.browse.resource_anchored_text(resource_id).await?;
            Ok(match answer {
                AnchoredTextAnswer::ExtractedText(extracted) => {
                    Read::Text(Text::Pdf(AnchoredText {
                        text: extracted.text,
                        items: extracted.items,
                    }))
                }
                AnchoredTextAnswer::ExtractionDeclined(extraction) => {
                    Read::Nothing(declined_as(extraction.declined))
                }
                AnchoredTextAnswer::AnchoredTextAbsent(absent) => Read::Absent(absent.kind),
            })
        }
    }
}
