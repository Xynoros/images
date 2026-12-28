//! A `yield` job: a document its model writes on a topic, from the context
//! gathered for it, uploaded as a new resource.
//!
//! The document is Markdown, plain text, or the Typst source a PDF is then
//! compiled from ([`pdf`]), as the job's output media type says. With `cite`,
//! the tokens the model cites its sources with are resolved before anything is
//! stored or compiled (`citations`), and those that name what the context
//! showed are linking annotations on the new resource ([`cited`]). The job's
//! result counts the citations made, and those the model wrote that were not.
//!
//! A stop that somebody asked for ends a job before it uploads: once its model
//! has answered, and once a compile has ended. It ends neither of the two. The
//! job says where it stands for as long as its model is awaited, and nothing
//! once that has answered. Once the resource is sent, the job runs to its end.
//!
//! A PDF's text is not its bytes. The job gives it one (`text`) whether or not
//! it cites, once the resource is there. The resource is whole without it, and
//! nothing about it fails the job.
//!
//! A service that is told to stop waits for the answer to what a job has sent,
//! and the job is then done: it makes no text and no citation after that.

mod cited;
pub(crate) mod document;
pub(crate) mod pdf;
pub mod prompt;

use bytes::Bytes;
use xynolog::claims::HeldYieldJob;
use xynolog::errors::XynologError;
use xynolog::media_types::{MEDIA_TYPES, MediaTypeCapabilities};
use xynolog::prelude::YieldNamespace;
use xynolog::service_texts::worker_messages_errors_unsupported_output;
use xynolog::timing::MAX_GENERATED_BYTES_COUNT;
use xynolog::types::{
    Annotation, AnnotationBodies, AnnotationBody, AnnotationSelector, BodyPurpose,
    GatheredContextFocus, GenerationJobParams, JobProgressCompleteGenerated,
    JobProgressCreatingResource, JobProgressGeneratingResource, JobProgressMessage,
    PutBinaryRequest, ResourceId, SpecificResource, SupportedMediaType, YieldJobDone,
    YieldJobResult, byte_source_of,
};
use xynolog_inference::client::InferenceClient;
use xynolog_pdf_text::extraction::ReadsPdfs;
use xynolog_typst::TypstCompiler;

pub(crate) use cited::PdfCitation;

use crate::citations::{
    CitableIds, GenerationCitation, collect_citable_ids, resolve_citation_tokens,
};
use crate::failure::{DeterministicJobError, GenerationFailed, WorkError};
use crate::reports::{Reports, report, reported, reports};
use crate::said;
use crate::work::{AtWork, Ended, Stood};
use prompt::Repair;

/// Does `job`, whose params are `params`, and answers how its work ended:
/// with a resource made, or let go of, where it was asked to stop. `stood` is
/// told once the resource is sent. `compiler` makes the PDF of a job for one,
/// and `readers` read its text.
///
/// Every report made has been taken by the time this answers.
///
/// A job for a format the registry does not mark generatable is refused, as
/// deterministic, before anything is asked or reported: the worker writes the
/// same formats on every attempt.
pub async fn generate<Model: InferenceClient>(
    at: &AtWork<'_, Model>,
    job: &HeldYieldJob,
    params: &GenerationJobParams,
    stood: &Stood,
    compiler: &TypstCompiler,
    readers: &dyn ReadsPdfs,
) -> Result<Ended<YieldJobResult>, WorkError> {
    let written_as = params
        .output_media_type
        .unwrap_or(SupportedMediaType::TextMarkdown);
    let generatable = || MEDIA_TYPES.iter().filter(|row| row.generatable);
    let Some(format) = generatable().find(|row| row.media_type == written_as.as_str()) else {
        let all: Vec<&str> = generatable().map(|row| row.media_type).collect();
        return Err(WorkError::Refused(DeterministicJobError::new(
            worker_messages_errors_unsupported_output(written_as.as_str(), &all.join(" or ")),
        )));
    };
    let (reports, told) = reports();
    let generating = Generating {
        at,
        job,
        params,
        stood,
        compiler,
        readers,
        written_as,
        format,
        citable: (params.cite == Some(true)).then(|| collect_citable_ids(Some(&params.context))),
        reports,
    };
    reported(job, told, generating.done()).await
}

/// A job being done.
struct Generating<'a, Model> {
    at: &'a AtWork<'a, Model>,
    job: &'a HeldYieldJob,
    params: &'a GenerationJobParams,
    stood: &'a Stood,
    compiler: &'a TypstCompiler,
    readers: &'a dyn ReadsPdfs,
    /// The format the job writes, and its row of the registry.
    written_as: SupportedMediaType,
    format: &'static MediaTypeCapabilities,
    /// What the context makes citable, where the job is to cite.
    citable: Option<CitableIds>,
    reports: Reports,
}

/// A document the model wrote, with its citation tokens resolved.
struct Document {
    text: String,
    citations: Vec<GenerationCitation>,
    /// How many citations its tokens asked for: one for each id of each,
    /// those that cite nothing among them.
    citations_written: usize,
    truncated: bool,
}

/// What is uploaded, with what it cites.
struct Made {
    bytes: Bytes,
    cites: Cites,
    /// As its [`Document`] has it, however few of them `cites` still holds.
    citations_written: usize,
    truncated: bool,
}

/// The claims of what is uploaded, by how it is read again.
enum Cites {
    InText {
        text: String,
        citations: Vec<GenerationCitation>,
    },
    InPdf(Vec<PdfCitation>),
}

impl<Model: InferenceClient> Generating<'_, Model> {
    /// Does it, and with that makes no more reports.
    async fn done(self) -> Result<Ended<YieldJobResult>, WorkError> {
        // A generation is one call with nothing to measure inside it: it is said to begin, again while it is awaited, and
        // to be done.
        self.say(
            5.0,
            JobProgressMessage::JobProgressGeneratingResource(JobProgressGeneratingResource::new()),
        );
        let made = match self.written_as {
            SupportedMediaType::ApplicationPdf => self.pdf().await?,
            _ => self.text().await?,
        };
        let Some(made) = made else {
            return Ok(Ended::Released(Vec::new()));
        };
        let new = self.uploaded(made.bytes.clone()).await?;
        // The citations are on the new resource, and are one batch.
        let citing = async {
            let citations = self.cited(made.cites, made.bytes, &new).await?;
            let committed = citations.len();
            self.commit(&new, citations).await?;
            Ok::<usize, WorkError>(committed)
        };
        let committed = tokio::select! {
            biased;
            () = self.at.stopping.cancelled() => 0,
            committed = citing => committed?,
        };
        Ok(Ended::Completed(YieldJobResult::YieldJobDone(
            YieldJobDone {
                truncated: made.truncated,
                citations: committed as u64,
                citations_dropped: (made.citations_written - committed) as u64,
            },
        )))
    }

    fn say(&self, percentage: f64, message: JobProgressMessage) {
        self.reports.say(report(percentage, message));
    }

    /// Says the resource is being made of a document there is.
    fn say_creating(&self) {
        let creating = JobProgressCreatingResource::new();
        self.say(
            95.0,
            JobProgressMessage::JobProgressCreatingResource(creating),
        );
    }

    /// Says the document is made, and whether it is whole: the last a job
    /// says, and what it says again while a PDF's text is made and while it
    /// waits for the record.
    fn say_complete(&self, truncated: bool) {
        let complete = JobProgressCompleteGenerated::new(truncated);
        self.say(
            100.0,
            JobProgressMessage::JobProgressCompleteGenerated(complete),
        );
    }

    /// Whether the job is to stop by now.
    fn cancelled(&self) -> bool {
        *self.job.cancelled().borrow()
    }

    /// The document the model writes, or none where the job was to stop by the
    /// time it answered.
    async fn document(&self, repair: Option<&Repair>) -> Result<Option<Document>, WorkError> {
        let written = document::written(self.at, self.params, self.written_as, repair, || {
            self.reports.say_again();
        })
        .await?;
        if self.cancelled() {
            return Ok(None);
        }
        let truncated = written.truncated;
        Ok(Some(match &self.citable {
            Some(citable) => {
                let resolved = resolve_citation_tokens(&written.document, citable, self.written_as)
                    .expect("a name is written in every format a document is");
                Document {
                    citations_written: resolved.citations.len() + resolved.dropped.len(),
                    text: resolved.content,
                    citations: resolved.citations,
                    truncated,
                }
            }
            None => Document {
                text: written.document,
                citations: Vec::new(),
                citations_written: 0,
                truncated,
            },
        }))
    }

    /// The text the job uploads, or none where it was asked to stop.
    async fn text(&self) -> Result<Option<Made>, WorkError> {
        let Some(document) = self.document(None).await? else {
            return Ok(None);
        };
        self.say_creating();
        within_budget(document.text.len())?;
        self.say_complete(document.truncated);
        Ok(Some(Made {
            bytes: document.text.clone().into(),
            cites: Cites::InText {
                text: document.text,
                citations: document.citations,
            },
            citations_written: document.citations_written,
            truncated: document.truncated,
        }))
    }

    /// The id of the resource that `bytes` become. They never travel on the
    /// bus: they are uploaded, and the upload's answer is the id.
    async fn uploaded(&self, bytes: Bytes) -> Result<ResourceId, WorkError> {
        let params = self.params;
        let record = self.job.record();
        // Where it is stored is the job's to say, and is used as given. A location whose extension is not the format's is
        // written all the same: whoever asked for the job chose both.
        let extension = self.format.extension;
        if !params.storage_uri.to_lowercase().ends_with(extension) {
            said::location_of_another_format(
                &record.job_id,
                &params.storage_uri,
                self.format.media_type,
                extension,
            )
            .write();
        }
        self.stood.sending();
        let created = self
            .at
            .client
            .yield_
            .resource(PutBinaryRequest {
                source_resource_id: Some(record.resource_id.clone()),
                // The record links the two, or binds the annotation the job was asked for on.
                source_annotation_id: match &params.context.focus {
                    GatheredContextFocus::Annotation(focus) => Some(focus.annotation.id.clone()),
                    GatheredContextFocus::Resource(_) => None,
                },
                generation_prompt: params.prompt.clone(),
                language: params.language.clone(),
                entity_types: params.entity_types.clone(),
                instrument: Some(self.at.instrument.to_vec()),
                job_id: Some(record.job_id.clone()),
                attempt: Some(record.attempt),
                ..PutBinaryRequest::new(
                    params.title.clone(),
                    byte_source_of(bytes),
                    self.format.media_type.to_owned(),
                    params.storage_uri.clone(),
                )
            })
            .await
            .map_err(|failure| match XynologError::from(failure) {
                refused if refused.status() == Some(409) => WorkError::PlaceTaken(refused),
                failure => WorkError::Gateway(failure),
            })?;
        Ok(created.resource_id)
    }

    /// Commits `annotations` to `resource`, and says it is still at it for as
    /// long as that takes.
    async fn commit(
        &self,
        resource: &ResourceId,
        annotations: Vec<Annotation>,
    ) -> Result<(), WorkError> {
        let instrument = Some(self.at.instrument.to_vec());
        let commit = self.job.commit(resource, annotations, instrument);
        Ok(self.reports.while_awaiting(commit).await?)
    }
}

/// The body of an annotation that links its target to `resource`: to the
/// `passage` of it, or to the resource as a whole.
fn linking_to(resource: &ResourceId, passage: Option<AnnotationSelector>) -> AnnotationBodies {
    AnnotationBodies::AnnotationBody(AnnotationBody::SpecificResource(SpecificResource {
        selector: passage,
        purpose: Some(BodyPurpose::Linking),
        ..SpecificResource::new(resource.clone())
    }))
}

/// Refuses what weighs more than a generation may, whatever made it so heavy.
fn within_budget(bytes: usize) -> Result<(), GenerationFailed> {
    if bytes > MAX_GENERATED_BYTES_COUNT {
        return Err(GenerationFailed::OverBudget { bytes });
    }
    Ok(())
}
