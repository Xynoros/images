//! The Archivist's HTTP surface: its health, its event log read by position, a
//! resource's files and description, a conversation and its runs, and the
//! uploads that store content and record it: a resource's, one more file's of a
//! resource, a conversation's message, and a text a model is given.

mod accept;
mod file;

use crate::anchored::{self, NotAdded as NoTextAdded, SentText};
use crate::archivist::{Archivist, Refusal, read_as, representation_of, text};
use crate::browse::RunRead;
use crate::conversations::{GivenText, Message, NoText, NotAdded, NotKept};
use crate::jobs::{ForJob, NotWritten, Unfit};
use crate::representations::{
    Addition, SentFile, Unaddable, add, bring, refuse_unsendable, said_made_with,
};
use crate::{browse, commands, content, conversations};
use accept::Chosen;
use axum::Router;
use axum::body::{Body, Bytes};
use axum::extract::{DefaultBodyLimit, FromRequest, Multipart, Path, Query, Request, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use file::Which;
use serde::Serialize;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::ops::RangeInclusive;
use std::sync::Arc;
use tokio::sync::RwLockWriteGuard;
use xynolog::channels::{Channel, YieldCreate};
use xynolog::gateway_http::{
    AnchoredTextUploadField, MessageUploadField, RepresentationUploadField, ResourceUploadField,
};
use xynolog::media_types::{base_media_type, capabilities_of};
use xynolog::roles::{XYNOLOG_SERVICE_ROLE, has_role};
use xynolog::service_texts::{
    archivist_messages_http_annotations_not_found, archivist_messages_http_content_no_checksum,
    archivist_messages_http_content_no_representation, archivist_messages_http_content_no_resource,
    archivist_messages_http_content_no_such_type, archivist_messages_http_content_read_failed,
    archivist_messages_http_content_text_not_yet,
    archivist_messages_http_conversation_events_bad_request,
    archivist_messages_http_conversation_events_read_failed,
    archivist_messages_http_conversation_read_not_found,
    archivist_messages_http_given_made_otherwise, archivist_messages_http_given_no_text,
    archivist_messages_http_given_not_json, archivist_messages_http_given_not_multipart,
    archivist_messages_http_given_refused, archivist_messages_http_given_unattributed,
    archivist_messages_http_message_anchored_text_type, archivist_messages_http_message_another,
    archivist_messages_http_message_misplaced, archivist_messages_http_message_not_an_id,
    archivist_messages_http_message_not_multipart, archivist_messages_http_message_refused,
    archivist_messages_http_message_unattributed,
    archivist_messages_http_message_unsupported_media,
    archivist_messages_http_principal_events_bad_request,
    archivist_messages_http_principal_events_read_failed,
    archivist_messages_http_representation_anchored_text_type,
    archivist_messages_http_representation_no_resource,
    archivist_messages_http_representation_not_multipart,
    archivist_messages_http_representation_place_empty,
    archivist_messages_http_representation_place_invalid,
    archivist_messages_http_representation_place_taken,
    archivist_messages_http_representation_refused,
    archivist_messages_http_representation_unattributed,
    archivist_messages_http_representation_unsupported_media,
    archivist_messages_http_resource_events_bad_request,
    archivist_messages_http_resource_events_read_failed,
    archivist_messages_http_run_read_no_conversation, archivist_messages_http_run_read_not_found,
    archivist_messages_http_stream_listing_failed,
    archivist_messages_http_upload_anchored_text_type,
    archivist_messages_http_upload_job_made_another,
    archivist_messages_http_upload_job_not_for_this, archivist_messages_http_upload_job_not_held,
    archivist_messages_http_upload_key_reused, archivist_messages_http_upload_not_multipart,
    archivist_messages_http_upload_place_empty, archivist_messages_http_upload_place_invalid,
    archivist_messages_http_upload_place_taken, archivist_messages_http_upload_refused,
    archivist_messages_http_upload_source_not_found, archivist_messages_http_upload_unattributed,
    archivist_messages_http_upload_unsupported_media,
    archivist_messages_http_vocabulary_events_bad_request,
    archivist_messages_http_vocabulary_events_read_failed,
};
use xynolog::types::{
    AddRepresentationResponse, AnchoredTextUpload, ArchivistEventsResponse, ArchivistHealth,
    ArchivistHealthActorsItem, ArchivistMessagesUnauthorized, ArchivistStream, ArchivistStreamName,
    ArchivistStreamsResponse, CommandErrorCode, ContentFormat, ConversationId,
    CreateResourceResponse, ErrorResponse, GetResourceResponse, GivenTextUpload, Instrument,
    JobAttempt, MessageUpload, PrincipalDid, RepresentationNotAcceptable,
    RepresentationNotAcceptableCode, RepresentationNotFound, RepresentationNotFoundCode,
    RepresentationRel, ResourceId, RunId, TurnId,
};
use xynolog_archivist_record::log::Events;
use xynolog_archivist_record::names::Place;
use xynolog_archivist_record::{Object, ids};
use xynolog_core::ids::resource_named_by;
use xynolog_core::streams::StreamName;
use xynolog_http_service::{IssuerVerifier, bearer_token};

pub struct Surface {
    pub archivist: Arc<Archivist>,
    pub verifier: IssuerVerifier,
    pub limits: Limits,
    pub unauthorized: Unauthorized,
}

/// The table's 401: its status, its body's `error`, and the
/// `WWW-Authenticate` header with a token presented and without, each checked
/// at boot as a status and a header.
pub struct Unauthorized {
    status: StatusCode,
    error: String,
    presented: HeaderValue,
    absent: HeaderValue,
}

impl Unauthorized {
    pub fn of(table: ArchivistMessagesUnauthorized) -> Result<Self, String> {
        let header = |value: &str| {
            HeaderValue::from_str(value)
                .map_err(|e| format!("archivist/messages.json's 401 challenge {value:?}: {e}"))
        };
        Ok(Unauthorized {
            status: StatusCode::from_u16(table.status.0)
                .map_err(|e| format!("archivist/messages.json's 401 status: {e}"))?,
            error: table.error,
            presented: header(&table.presented)?,
            absent: header(&table.absent)?,
        })
    }
}

/// The limits the Archivist's API states: the most events one answer of a stream
/// of each kind holds (`x-xynolog-limits`), and the characters the
/// `Idempotency-Key` of each kind of upload may have.
pub struct Limits {
    resource_events: usize,
    vocabulary_events: usize,
    principal_events: usize,
    conversation_events: usize,
    upload_key: RangeInclusive<usize>,
    representation_key: RangeInclusive<usize>,
}

impl Limits {
    /// Read from the Archivist's API document; one it does not state is a
    /// document the Archivist was not built against, and it does not start.
    pub fn of(document: &Value) -> Result<Limits, String> {
        let most_events = |path: &str| -> Result<usize, String> {
            document["paths"][path]["get"]["x-xynolog-limits"]["maxEvents"]
                .as_u64()
                .and_then(|limit| usize::try_from(limit).ok())
                .ok_or_else(|| format!("the Archivist's API states no maxEvents for get {path}"))
        };
        let key = |path: &str| -> Result<RangeInclusive<usize>, String> {
            let schema = document["paths"][path]["post"]["parameters"]
                .as_array()
                .and_then(|parameters| {
                    parameters
                        .iter()
                        .find(|p| p["in"] == "header" && p["name"] == "Idempotency-Key")
                })
                .map(|parameter| &parameter["schema"])
                .ok_or_else(|| {
                    format!("the Archivist's API declares no Idempotency-Key for post {path}")
                })?;
            let (Some(shortest), Some(longest)) =
                (schema["minLength"].as_u64(), schema["maxLength"].as_u64())
            else {
                return Err(format!(
                    "the Archivist's API states no minLength and maxLength for post {path}'s Idempotency-Key"
                ));
            };
            Ok(shortest as usize..=longest as usize)
        };
        Ok(Limits {
            resource_events: most_events("/events/resources/{resourceId}")?,
            vocabulary_events: most_events("/events/vocabulary")?,
            principal_events: most_events("/events/principals/{principalDid}")?,
            conversation_events: most_events("/events/conversations/{conversationId}")?,
            upload_key: key("/resources")?,
            representation_key: key("/resources/{id}/representations")?,
        })
    }
}

type Shared = State<Arc<Surface>>;

fn json_reply(status: StatusCode, body: &impl Serialize) -> Response {
    let body = xynolog::json_number::to_string(body)
        .expect("a reply of the Archivist's API types is JSON, its numbers finite");
    let mut response = (status, body).into_response();
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    response
}

fn error(status: StatusCode, message: &str) -> Response {
    json_reply(
        status,
        &ErrorResponse {
            error: message.to_owned(),
            code: None,
            hint: None,
            details: None,
        },
    )
}

/// The refusal of a caller that is not a service of this knowledge base: a
/// token of its issuer, for its audience, carrying the service role, is
/// admitted, and anything else is refused alike.
async fn refusal(surface: &Surface, headers: &HeaderMap) -> Option<Response> {
    let presented = bearer_token(headers);
    let admitted = match &presented {
        Some(token) => surface
            .verifier
            .verify(token)
            .await
            .is_ok_and(|claims| has_role(&claims, XYNOLOG_SERVICE_ROLE)),
        None => false,
    };
    if admitted {
        return None;
    }
    let unauthorized = &surface.unauthorized;
    let mut refusal = error(unauthorized.status, &unauthorized.error);
    let challenge = if presented.is_some() {
        &unauthorized.presented
    } else {
        &unauthorized.absent
    };
    refusal
        .headers_mut()
        .insert(header::WWW_AUTHENTICATE, challenge.clone());
    Some(refusal)
}

async fn health() -> Response {
    json_reply(
        StatusCode::OK,
        &ArchivistHealth::new(vec![
            ArchivistHealthActorsItem::Stower,
            ArchivistHealthActorsItem::Browser,
            ArchivistHealthActorsItem::CloneTokenManager,
        ]),
    )
}

async fn not_found() -> StatusCode {
    StatusCode::NOT_FOUND
}

async fn resource_events(
    State(surface): Shared,
    Path(resource_id): Path<String>,
    Query(query): Query<HashMap<String, String>>,
    headers: HeaderMap,
) -> Response {
    let read = StreamRead {
        stream: ResourceId::new(resource_id).ok().map(StreamName::Resource),
        at_most: surface.limits.resource_events,
        bad_request: archivist_messages_http_resource_events_bad_request,
        failed: archivist_messages_http_resource_events_read_failed,
    };
    read.answered(&surface, &query, &headers).await
}

async fn vocabulary_events(
    State(surface): Shared,
    Query(query): Query<HashMap<String, String>>,
    headers: HeaderMap,
) -> Response {
    let read = StreamRead {
        stream: Some(StreamName::Vocabulary),
        at_most: surface.limits.vocabulary_events,
        bad_request: archivist_messages_http_vocabulary_events_bad_request,
        failed: archivist_messages_http_vocabulary_events_read_failed,
    };
    read.answered(&surface, &query, &headers).await
}

async fn principal_events(
    State(surface): Shared,
    Path(principal_did): Path<String>,
    Query(query): Query<HashMap<String, String>>,
    headers: HeaderMap,
) -> Response {
    let read = StreamRead {
        stream: PrincipalDid::new(principal_did)
            .ok()
            .map(StreamName::Principal),
        at_most: surface.limits.principal_events,
        bad_request: archivist_messages_http_principal_events_bad_request,
        failed: archivist_messages_http_principal_events_read_failed,
    };
    read.answered(&surface, &query, &headers).await
}

async fn conversation_events(
    State(surface): Shared,
    Path(conversation_id): Path<String>,
    Query(query): Query<HashMap<String, String>>,
    headers: HeaderMap,
) -> Response {
    let read = StreamRead {
        stream: ConversationId::new(conversation_id)
            .ok()
            .map(StreamName::Conversation),
        at_most: surface.limits.conversation_events,
        bad_request: archivist_messages_http_conversation_events_bad_request,
        failed: archivist_messages_http_conversation_events_read_failed,
    };
    read.answered(&surface, &query, &headers).await
}

/// A read of a stream by position, and what its operation says of it.
struct StreamRead {
    /// None where the path names no stream of the operation's kind.
    stream: Option<StreamName>,
    at_most: usize,
    bad_request: fn() -> String,
    failed: fn() -> String,
}

impl StreamRead {
    async fn answered(
        self,
        surface: &Surface,
        query: &HashMap<String, String>,
        headers: &HeaderMap,
    ) -> Response {
        if let Some(refusal) = refusal(surface, headers).await {
            return refusal;
        }
        let from = query
            .get("fromSequence")
            .filter(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
            .and_then(|n| n.parse::<u64>().ok())
            .filter(|n| *n >= 1);
        let (Some(from), Some(stream)) = (from, self.stream) else {
            return error(StatusCode::BAD_REQUEST, &(self.bad_request)());
        };
        let read = surface
            .archivist
            .events_from(&stream, from, self.at_most)
            .and_then(|(events, last_sequence)| {
                Ok(ArchivistEventsResponse {
                    events: events
                        .into_iter()
                        .map(|event| read_as(Value::Object(event), "a stored event"))
                        .collect::<Result<_, _>>()?,
                    last_sequence,
                })
            });
        match read {
            Ok(answer) => json_reply(StatusCode::OK, &answer),
            Err(refusal) => {
                xynolog_logging::error(
                    "Event read failed",
                    json!({ "component": "archivist", "stream": stream.to_string(), "error": refusal.message }),
                );
                error(StatusCode::INTERNAL_SERVER_ERROR, &(self.failed)())
            }
        }
    }
}

async fn streams(State(surface): Shared, headers: HeaderMap) -> Response {
    if let Some(refusal) = refusal(&surface, &headers).await {
        return refusal;
    }
    match surface.archivist.streams() {
        Ok(streams) => json_reply(
            StatusCode::OK,
            &ArchivistStreamsResponse {
                streams: streams
                    .into_iter()
                    .map(|(stream, last_sequence)| ArchivistStream {
                        name: ArchivistStreamName(stream.to_string()),
                        last_sequence,
                    })
                    .collect(),
            },
        ),
        Err(refusal) => {
            xynolog_logging::error(
                "Stream listing failed",
                json!({ "component": "archivist", "error": refusal.message }),
            );
            error(
                StatusCode::INTERNAL_SERVER_ERROR,
                &archivist_messages_http_stream_listing_failed(),
            )
        }
    }
}

async fn content(
    State(surface): Shared,
    Path(resource_id): Path<String>,
    Query(query): Query<HashMap<String, String>>,
    headers: HeaderMap,
) -> Response {
    if let Some(refusal) = refusal(&surface, &headers).await {
        return refusal;
    }
    let checksum = query.get("checksum").map(String::as_str);
    content_of(&surface.archivist, &resource_id, checksum, &headers).await
}

/// Answer a read of a resource that carries `headers`: with its representation
/// whose bytes have `checksum`, or, where it names none, with what its
/// `Accept` prefers.
async fn content_of(
    archivist: &Archivist,
    resource_id: &str,
    checksum: Option<&str>,
    headers: &HeaderMap,
) -> Response {
    let unread = |why: &str| {
        log_unread(resource_id, why);
        error(
            StatusCode::INTERNAL_SERVER_ERROR,
            &archivist_messages_http_content_read_failed(),
        )
    };
    let view = match ids::is_safe(resource_id) {
        true => archivist.held_view(resource_id),
        false => Ok(None),
    };
    let view = match view {
        Ok(view) => view,
        Err(refusal) => return unread(&refusal.message),
    };
    let Some(view) = view else {
        return json_reply(
            StatusCode::NOT_FOUND,
            &RepresentationNotFound {
                error: archivist_messages_http_content_no_resource(resource_id),
                code: RepresentationNotFoundCode::Resource,
                hint: None,
                details: None,
            },
        );
    };
    let not_held = |error: String| {
        json_reply(
            StatusCode::NOT_FOUND,
            &RepresentationNotFound {
                error,
                code: RepresentationNotFoundCode::Representation,
                hint: None,
                details: None,
            },
        )
    };
    let no_bytes = || {
        not_held(archivist_messages_http_content_no_representation(
            resource_id,
        ))
    };
    let representation = match checksum {
        // The display, where another has the same bytes.
        Some(checksum) => match representation_of(&view, checksum) {
            Some(named) => named,
            None => {
                return not_held(archivist_messages_http_content_no_checksum(
                    resource_id,
                    checksum,
                ));
            }
        },
        None => match accept::chosen(&view, headers) {
            Ok(Chosen::Representation(preferred)) => preferred,
            Ok(Chosen::Description) => {
                return match browse::resource_graph(archivist, view) {
                    Ok(graph) => description(&graph),
                    Err(refusal) => unread(&refusal.message),
                };
            }
            Ok(Chosen::NotAcceptable(code)) => return not_acceptable(resource_id, code),
            Ok(Chosen::NoContent) => return no_bytes(),
            Err(why) => return unread(&why.to_string()),
        },
    };
    let Some(uri) = text(representation, "storageUri") else {
        return no_bytes();
    };
    let which = Which {
        media_type: accept::media_type_of(representation),
        checksum: text(representation, "checksum"),
        by_accept: checksum.is_none(),
    };
    let served = match archivist.content.resolve(uri) {
        Ok(path) => file::served(resource_id, path, which, headers)
            .await
            .map_err(|e| e.to_string()),
        Err(refused) => Err(refused),
    };
    served.unwrap_or_else(|why| unread(&why))
}

/// The answer to a read that prefers a resource's description.
fn description(graph: &GetResourceResponse) -> Response {
    let mut response = json_reply(StatusCode::OK, graph);
    let headers = response.headers_mut();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/ld+json; charset=utf-8"),
    );
    headers.insert(header::VARY, HeaderValue::from_static("Accept"));
    response
}

/// The answer to a read whose `Accept` allows nothing the resource has.
fn not_acceptable(resource_id: &str, code: RepresentationNotAcceptableCode) -> Response {
    let error = match code {
        RepresentationNotAcceptableCode::NotYet => {
            archivist_messages_http_content_text_not_yet(resource_id)
        }
        RepresentationNotAcceptableCode::NoSuchType => {
            archivist_messages_http_content_no_such_type(resource_id)
        }
    };
    json_reply(
        StatusCode::NOT_ACCEPTABLE,
        &RepresentationNotAcceptable {
            error,
            code,
            hint: None,
            details: None,
        },
    )
}

fn log_unread(resource_id: &str, why: &str) {
    xynolog_logging::error(
        "Content read failed",
        json!({ "component": "archivist", "resourceId": resource_id, "error": why }),
    );
}

async fn annotations(
    State(surface): Shared,
    Path(resource_id): Path<String>,
    headers: HeaderMap,
) -> Response {
    if let Some(refusal) = refusal(&surface, &headers).await {
        return refusal;
    }
    let held = match ids::is_safe(&resource_id) {
        true => browse::resource_annotations(&surface.archivist, &resource_id),
        false => Ok(None),
    };
    match held {
        Ok(Some(held)) => json_reply(StatusCode::OK, &held),
        Ok(None) => error(
            StatusCode::NOT_FOUND,
            &archivist_messages_http_annotations_not_found(),
        ),
        Err(refusal) => {
            xynolog_logging::error(
                "Annotations read failed",
                json!({ "component": "archivist", "resourceId": resource_id, "error": refusal.message }),
            );
            error(StatusCode::INTERNAL_SERVER_ERROR, "internal error")
        }
    }
}

/// The answer to a read of the conversation `id` that failed, and why.
fn conversation_unread(id: &ConversationId, refusal: &Refusal) -> Response {
    xynolog_logging::error(
        "Conversation read failed",
        json!({ "component": "archivist", "conversationId": id, "error": refusal.message }),
    );
    error(StatusCode::INTERNAL_SERVER_ERROR, "internal error")
}

async fn conversation(
    State(surface): Shared,
    Path(conversation_id): Path<String>,
    headers: HeaderMap,
) -> Response {
    if let Some(refusal) = refusal(&surface, &headers).await {
        return refusal;
    }
    let not_found = || {
        error(
            StatusCode::NOT_FOUND,
            &archivist_messages_http_conversation_read_not_found(),
        )
    };
    let Ok(id) = ConversationId::new(conversation_id) else {
        return not_found();
    };
    match browse::conversation(&surface.archivist, &id) {
        Ok(Some(conversation)) => json_reply(StatusCode::OK, &conversation),
        Ok(None) => not_found(),
        Err(refusal) => conversation_unread(&id, &refusal),
    }
}

async fn conversation_run(
    State(surface): Shared,
    Path((conversation_id, run_id)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    if let Some(refusal) = refusal(&surface, &headers).await {
        return refusal;
    }
    let not_found = |message: String| error(StatusCode::NOT_FOUND, &message);
    let Ok(id) = ConversationId::new(conversation_id) else {
        return not_found(archivist_messages_http_run_read_no_conversation());
    };
    let read = match RunId::new(run_id) {
        Ok(run_id) => browse::conversation_run(&surface.archivist, &id, &run_id),
        // No run has it, and the conversation may not be there either.
        Err(_) => browse::conversation(&surface.archivist, &id).map(|found| match found {
            Some(_) => RunRead::NoRun,
            None => RunRead::NoConversation,
        }),
    };
    match read {
        Ok(RunRead::Run(run)) => json_reply(StatusCode::OK, &run),
        Ok(RunRead::NoRun) => not_found(archivist_messages_http_run_read_not_found()),
        Ok(RunRead::NoConversation) => {
            not_found(archivist_messages_http_run_read_no_conversation())
        }
        Err(refusal) => conversation_unread(&id, &refusal),
    }
}

fn bad(message: impl AsRef<str>) -> Response {
    error(StatusCode::BAD_REQUEST, message.as_ref())
}

/// The id of the resource `principal`'s upload under `key` records, where it is
/// for no job. The resource is the Archivist's memory of the key, for as long as it
/// is held.
fn keyed_id(principal: &str, key: &str) -> ResourceId {
    resource_named_by([principal, key])
}

/// The attempt that a field of an upload names.
fn attempt_in(sent: &str) -> Result<JobAttempt, String> {
    let attempt = sent.parse().ok().filter(|attempt| *attempt > 0);
    attempt
        .map(JobAttempt)
        .ok_or_else(|| "attempt is not the number of an attempt".to_owned())
}

/// What an upload says of `member`, as a command holds it: nothing where it
/// has no part of that name, nor where a part that is text is blank. A part
/// sent as JSON that is not what the member is refuses the upload, by the
/// member's name. Every member of `ResourceUpload` is named here, so one that
/// Protocol adds does not compile until it is read.
fn stated(
    fields: &HashMap<String, String>,
    member: ResourceUploadField,
) -> Result<Option<Value>, String> {
    let name = member.name();
    let Some(sent) = fields.get(name) else {
        return Ok(None);
    };
    let text = || (!sent.is_empty()).then_some(sent);
    let json = || serde_json::from_str::<Value>(sent).map_err(|_| format!("{name} is not JSON"));
    match member {
        // Their bytes are stored, and the record holds their checksums.
        ResourceUploadField::File | ResourceUploadField::Representation => Ok(None),
        // What it says is recorded of each further file by itself.
        ResourceUploadField::RepresentationFields => Ok(None),
        ResourceUploadField::Name
        | ResourceUploadField::Format
        | ResourceUploadField::StorageUri
        | ResourceUploadField::Language
        | ResourceUploadField::SourceAnnotationId
        | ResourceUploadField::SourceResourceId
        | ResourceUploadField::GenerationPrompt
        | ResourceUploadField::JobId
        | ResourceUploadField::CloneToken => Ok(text().map(|text| json!(text))),
        ResourceUploadField::Attempt => {
            let attempt = text().map(|sent| attempt_in(sent)).transpose()?;
            Ok(attempt.map(|attempt| json!(attempt)))
        }
        ResourceUploadField::IsDraft | ResourceUploadField::ArchiveOriginal => {
            Ok(text().map(|text| json!(text == "true")))
        }
        ResourceUploadField::EntityTypes => {
            let names = json()?;
            if !names
                .as_array()
                .is_some_and(|names| names.iter().all(Value::is_string))
            {
                return Err(format!("{name} is not a JSON array of names"));
            }
            Ok(Some(names))
        }
        ResourceUploadField::Instrument => said_made_with(sent).map(|said| Some(json!(said))),
        ResourceUploadField::OriginatedFrom => {
            let origin = json()?;
            match xynolog_core::spec::problems("ResourceOrigin", &origin) {
                Some(_) => Err(format!("{name} is not a ResourceOrigin")),
                None => Ok(Some(origin)),
            }
        }
    }
}

/// The command an upload's fields make: a copy when they carry a clone
/// token, a new resource otherwise.
fn recording(fields: &HashMap<String, String>, principal: &str) -> Result<(bool, Object), String> {
    let copies = stated(fields, ResourceUploadField::CloneToken)?.is_some();
    let mut command = Object::new();
    command.insert("_userId".into(), json!(principal));
    let mut source = Object::new();
    for member in ResourceUploadField::ALL {
        let read = match member {
            ResourceUploadField::Name
            | ResourceUploadField::Format
            | ResourceUploadField::StorageUri
            | ResourceUploadField::Instrument => true,
            ResourceUploadField::CloneToken | ResourceUploadField::ArchiveOriginal => copies,
            _ => !copies,
        };
        if !read {
            continue;
        }
        let Some(value) = stated(fields, member)? else {
            continue;
        };
        match member {
            ResourceUploadField::CloneToken => command.insert("token".into(), value),
            ResourceUploadField::SourceResourceId => source.insert("resourceId".into(), value),
            ResourceUploadField::SourceAnnotationId => source.insert("annotationId".into(), value),
            _ => command.insert(member.name().into(), value),
        };
    }
    if !source.is_empty() {
        command.insert("generatedFrom".into(), Value::Object(source));
    }
    Ok((copies, command))
}

/// The words an upload's route refuses with, where each route has its own.
struct UploadRefusals {
    unattributed: fn() -> String,
    not_multipart: fn() -> String,
}

/// An upload from an admitted caller, its body taken whole and not yet read.
struct Attributed {
    /// Who the gateway says it is from.
    principal: String,
    request: Request,
}

/// The header `name` of a request, with no space around it: nothing where it
/// is not there or is not text.
fn header_text(headers: &HeaderMap, name: &str) -> String {
    headers
        .get(name)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .trim()
        .to_owned()
}

impl Attributed {
    /// Take an upload. The whole body is taken before anything is answered:
    /// a caller still sending when the answer closes the connection reads no
    /// answer.
    async fn take(
        surface: &Surface,
        request: Request,
        refusals: &UploadRefusals,
    ) -> Result<Attributed, Box<Response>> {
        let refused = |message: String| Err(Box::new(bad(message)));
        let (parts, body) = request.into_parts();
        let Ok(body) = axum::body::to_bytes(body, usize::MAX).await else {
            return refused((refusals.not_multipart)());
        };
        let headers = parts.headers.clone();
        let request = Request::from_parts(parts, Body::from(body));
        if let Some(refusal) = refusal(surface, &headers).await {
            return Err(Box::new(refusal));
        }
        let principal = header_text(&headers, "xynolog-principal");
        if principal.is_empty() {
            return refused((refusals.unattributed)());
        }
        Ok(Attributed { principal, request })
    }
}

/// An upload of a resource or of one more file of one, which its caller names
/// by a key.
struct Sent {
    /// Who the gateway says it is from.
    principal: String,
    key: String,
    request: Request,
}

impl Sent {
    async fn take(
        surface: &Surface,
        request: Request,
        lengths: &RangeInclusive<usize>,
        refusals: &UploadRefusals,
    ) -> Result<Sent, Box<Response>> {
        let refused = |message: String| Err(Box::new(bad(message)));
        let Attributed { principal, request } =
            Attributed::take(surface, request, refusals).await?;
        let headers = request.headers();
        let Some(key) = headers.get("idempotency-key") else {
            return refused(
                "Idempotency-Key is required: it names the upload on every attempt at it".into(),
            );
        };
        let Ok(key) = key.to_str() else {
            return refused(
                "The Idempotency-Key is not text: only visible ASCII characters".into(),
            );
        };
        if !lengths.contains(&key.chars().count()) {
            return refused(format!(
                "The Idempotency-Key must be {} to {} characters",
                lengths.start(),
                lengths.end()
            ));
        }
        let key = key.to_owned();
        Ok(Sent {
            principal,
            key,
            request,
        })
    }
}

/// The part an upload's file is, on either route.
const FILE: &str = ResourceUploadField::File.name();
/// The part each further file of a resource's upload is.
const FURTHER: &str = ResourceUploadField::Representation.name();
/// The field an upload names what it makes by, on every route that has one.
const NAME: &str = ResourceUploadField::Name.name();

/// An upload's multipart form: its fields, a blank one too, its file, and its
/// further files in their order.
#[derive(Default)]
struct Form {
    fields: HashMap<String, String>,
    file: Option<Bytes>,
    further: Vec<Bytes>,
}

impl Form {
    /// None for a body that is not multipart/form-data.
    async fn read(request: Request) -> Option<Form> {
        let mut parts = Multipart::from_request(request, &()).await.ok()?;
        let mut form = Form::default();
        while let Some(part) = parts.next_field().await.ok()? {
            let name = part.name().unwrap_or_default().to_owned();
            let is_file = part.file_name().is_some();
            let bytes = part.bytes().await.ok()?;
            match name.as_str() {
                FILE if is_file => form.file = Some(bytes),
                FURTHER if is_file => form.further.push(bytes),
                _ => {
                    form.fields
                        .insert(name, String::from_utf8_lossy(&bytes).into_owned());
                }
            }
        }
        Some(form)
    }

    /// The form as its schema reads it: a field left blank is not sent, except
    /// a name, which its schema refuses for its length.
    fn as_an_object(&self) -> Object {
        let mut form: Object = self
            .fields
            .iter()
            .filter(|(name, value)| !value.is_empty() || *name == NAME)
            .map(|(name, value)| (name.clone(), json!(value)))
            .collect();
        // A field of that name is no file. Of the file itself, whose bytes are
        // not text, the schema is asked only whether it is there.
        form.remove(FILE);
        if self.file.is_some() {
            form.insert(FILE.into(), json!(""));
        }
        form
    }

    /// The file and the fields, of a form that is what `schema` says; or else
    /// what the schema refuses.
    fn held_to(self, schema: &str) -> Result<(Bytes, HashMap<String, String>), String> {
        let form = Value::Object(self.as_an_object());
        if let Some(problems) = xynolog_core::spec::problems(schema, &form) {
            return Err(problems);
        }
        let file = self.file.expect("an upload's schema requires its file");
        Ok((file, self.fields))
    }
}

/// The files an upload brings beside the display, each as its place in
/// `representationFields` says it is.
fn additions(
    archivist: &Archivist,
    fields: Option<&String>,
    further: Vec<Bytes>,
) -> Result<Vec<Addition>, Unaddable> {
    let described = match fields {
        None => Vec::new(),
        Some(fields) => match serde_json::from_str::<Value>(fields) {
            Ok(Value::Array(described)) => described,
            _ => return Err(Unaddable::Fields("not a JSON array".into())),
        },
    };
    if described.len() != further.len() {
        return Err(Unaddable::Fields(format!(
            "it describes {} files, and the upload has {} representation parts",
            described.len(),
            further.len()
        )));
    }
    described
        .iter()
        .zip(further)
        .map(|(fields, bytes)| Addition::new(archivist, fields, bytes))
        .collect()
}

/// The refusal of a whole upload for one of its files.
fn upload_unaddable(why: Unaddable) -> Response {
    match why {
        Unaddable::Fields(problems) => bad(format!("representationFields: {problems}")),
        Unaddable::MediaType(base) => bad(archivist_messages_http_upload_unsupported_media(&base)),
        Unaddable::AnchoredTextType(base) => {
            bad(archivist_messages_http_upload_anchored_text_type(&base))
        }
        Unaddable::NoPlace(refusal) => bad(archivist_messages_http_upload_place_invalid(&refusal)),
        Unaddable::Taken(uri) => error(
            StatusCode::CONFLICT,
            &archivist_messages_http_upload_place_taken(&uri),
        ),
        Unaddable::Empty(uri) => error(
            StatusCode::CONFLICT,
            &archivist_messages_http_upload_place_empty(&uri),
        ),
        Unaddable::Failed(refusal) => upload_refused(&refusal),
    }
}

fn upload_refused(refusal: &Refusal) -> Response {
    xynolog_logging::warn(
        "Upload not recorded",
        json!({ "component": "archivist", "error": refusal.message }),
    );
    error(
        StatusCode::INTERNAL_SERVER_ERROR,
        &archivist_messages_http_upload_refused(&refusal.message),
    )
}

async fn upload(State(surface): Shared, request: Request) -> Response {
    let refusals = UploadRefusals {
        unattributed: archivist_messages_http_upload_unattributed,
        not_multipart: archivist_messages_http_upload_not_multipart,
    };
    match Sent::take(&surface, request, &surface.limits.upload_key, &refusals).await {
        Ok(sent) => recorded(&surface.archivist, sent).await,
        Err(answer) => *answer,
    }
}

/// Record the resource an upload is, and answer it.
async fn recorded(archivist: &Archivist, sent: Sent) -> Response {
    let Some(mut form) = Form::read(sent.request).await else {
        return bad(archivist_messages_http_upload_not_multipart());
    };
    let further = std::mem::take(&mut form.further);
    let (file, fields) = match form.held_to("ResourceUpload") {
        Ok(held) => held,
        Err(problems) => return bad(problems),
    };
    let format = &fields[ResourceUploadField::Format.name()];
    if let Err(why) = refuse_unsendable(format) {
        return bad(why);
    }
    let base = base_media_type(format);
    if capabilities_of(&base).is_none() {
        return bad(archivist_messages_http_upload_unsupported_media(&base));
    }
    if anchored::is_its_media_type(&base) {
        return bad(archivist_messages_http_upload_anchored_text_type(&base));
    }
    let shown_at = &fields[ResourceUploadField::StorageUri.name()];
    let shown = match archivist.content.place_sent(shown_at) {
        Ok(place) => place,
        Err(why) => return bad(archivist_messages_http_upload_place_invalid(&why)),
    };
    let (is_clone, mut command) = match recording(&fields, &sent.principal) {
        Ok(recording) => recording,
        Err(why) => return bad(why),
    };
    let checksum = tokio::task::block_in_place(|| content::checksum(&file));
    command.insert("contentChecksum".into(), json!(checksum));
    command.insert("byteSize".into(), json!(file.len()));
    let described = fields.get(ResourceUploadField::RepresentationFields.name());
    let additions = match additions(archivist, described, further) {
        Ok(additions) => additions,
        Err(why) => return upload_unaddable(why),
    };

    // Its job names the resource, or else its key does, so an upload sent again
    // finds the one its first attempt recorded, and is held to it before anything
    // is stored.
    let named = commands::named_by_its_job(&command);
    let is_for_a_job = named.is_some();
    let resource_id = named.unwrap_or_else(|| keyed_id(&sent.principal, &sent.key));
    let _resource = archivist.resources.hold(&resource_id).await;
    let _places = archivist
        .places
        .hold_all(
            additions
                .iter()
                .map(Addition::place)
                .chain([&shown])
                .map(Place::key)
                .collect(),
        )
        .await;
    // One with further files takes its files out again when it is refused. So
    // does one that makes a copy, and one for a job: until the resource is
    // recorded the clone token may be spent or run out, or the job end, and
    // then nothing records the file.
    let (_shared, alone) = match additions.is_empty() && !is_clone && !is_for_a_job {
        true => (Some(archivist.files.read().await), None),
        false => (None, Some(archivist.files.write().await)),
    };
    let made_by_this_upload: Result<bool, NotRecorded> = async {
        let made = archivist.events(&resource_id, Events::first)?;
        if let Some(made) = &made
            && !commands::repeats(archivist, &command, is_clone, made, &resource_id)?
        {
            return Ok(false);
        }
        let is_made = made.is_some();
        if !is_made {
            // A file stored for what is refused then would keep its place.
            commands::refuse_unrecordable(archivist, &command, is_clone)?;
        }
        let view = tokio::task::block_in_place(|| archivist.record().view(&resource_id))?;
        let display = SentFile {
            uri: shown_at.clone(),
            place: shown,
            checksum,
            bytes: file,
        };
        let brought = bring(archivist, is_made, view.as_ref(), display, additions).await?;
        drop(view);
        if !is_made {
            let created = if is_clone {
                commands::clone_create(archivist, &command, &resource_id)
                    .await
                    .map(drop)
                    .map_err(NotWritten::from)
            } else {
                commands::yield_create(archivist, &command, &resource_id)
                    .await
                    .map(drop)
            };
            if let Err(why) = created {
                // Its event may be in the log, and what follows it have failed.
                // And an upload that shares the tree's files cannot tell that
                // nobody has recorded its own. Sent again, it records what it
                // left.
                let recorded = archivist.events(&resource_id, Events::first);
                if alone.is_some() && recorded.is_ok_and(|first| first.is_none()) {
                    brought.take_back(archivist).await;
                }
                return Err(why.into());
            }
        }
        // It is not refused any more, and takes nothing out.
        let _shared = alone.map(RwLockWriteGuard::downgrade);
        for file in brought.further {
            file.record(archivist, &sent.principal, &resource_id)
                .await?;
        }
        Ok(true)
    }
    .await;
    match made_by_this_upload {
        Ok(true) => json_reply(StatusCode::OK, &CreateResourceResponse { resource_id }),
        Ok(false) => error(
            StatusCode::UNPROCESSABLE_ENTITY,
            &archivist_messages_http_upload_key_reused(),
        ),
        Err(why) => unrecorded(why),
    }
}

/// Why an upload records no resource.
enum NotRecorded {
    /// One of its files is refused.
    File(Unaddable),
    Resource(NotWritten),
}

impl From<Unaddable> for NotRecorded {
    fn from(why: Unaddable) -> NotRecorded {
        NotRecorded::File(why)
    }
}

impl From<NotWritten> for NotRecorded {
    fn from(why: NotWritten) -> NotRecorded {
        NotRecorded::Resource(why)
    }
}

impl<E: Into<Refusal>> From<E> for NotRecorded {
    fn from(why: E) -> NotRecorded {
        NotRecorded::Resource(NotWritten::Refused(why.into()))
    }
}

/// The answer to an upload that records no resource.
fn unrecorded(why: NotRecorded) -> Response {
    let why = match why {
        NotRecorded::File(why) => return upload_unaddable(why),
        NotRecorded::Resource(NotWritten::Refused(refusal)) => {
            return match refusal.code {
                Some(CommandErrorCode::NotFound) => error(
                    StatusCode::NOT_FOUND,
                    &archivist_messages_http_upload_source_not_found(),
                ),
                _ => upload_refused(&refusal),
            };
        }
        NotRecorded::Resource(NotWritten::ForItsJob(why)) => why,
    };
    let refusal = why.of_a_command(YieldCreate::NAME);
    let (status, message) = match why {
        Unfit::Unassigned { .. } | Unfit::HeldBy { .. } | Unfit::NotOpen { .. } => (
            StatusCode::PRECONDITION_FAILED,
            archivist_messages_http_upload_job_not_held(&refusal),
        ),
        Unfit::HalfCited | Unfit::Sourceless | Unfit::NotForThis { .. } => (
            StatusCode::BAD_REQUEST,
            archivist_messages_http_upload_job_not_for_this(&refusal),
        ),
        Unfit::MadeAnother { .. } => (
            StatusCode::UNPROCESSABLE_ENTITY,
            archivist_messages_http_upload_job_made_another(&refusal),
        ),
    };
    error(status, &message)
}

/// The refusal of a file added to a resource.
fn unaddable(why: Unaddable) -> Response {
    match why {
        Unaddable::Fields(problems) => bad(problems),
        Unaddable::MediaType(base) => bad(
            archivist_messages_http_representation_unsupported_media(&base),
        ),
        Unaddable::AnchoredTextType(base) => bad(
            archivist_messages_http_representation_anchored_text_type(&base),
        ),
        Unaddable::NoPlace(refusal) => bad(archivist_messages_http_representation_place_invalid(
            &refusal,
        )),
        Unaddable::Taken(uri) => error(
            StatusCode::CONFLICT,
            &archivist_messages_http_representation_place_taken(&uri),
        ),
        Unaddable::Empty(uri) => error(
            StatusCode::CONFLICT,
            &archivist_messages_http_representation_place_empty(&uri),
        ),
        Unaddable::Failed(refusal) => {
            xynolog_logging::warn(
                "Representation not added",
                json!({ "component": "archivist", "error": refusal.message }),
            );
            error(
                StatusCode::INTERNAL_SERVER_ERROR,
                &archivist_messages_http_representation_refused(&refusal.message),
            )
        }
    }
}

async fn add_representation(
    State(surface): Shared,
    Path(resource_id): Path<String>,
    request: Request,
) -> Response {
    let refusals = UploadRefusals {
        unattributed: archivist_messages_http_representation_unattributed,
        not_multipart: archivist_messages_http_representation_not_multipart,
    };
    let lengths = &surface.limits.representation_key;
    match Sent::take(&surface, request, lengths, &refusals).await {
        Ok(sent) => added(&surface.archivist, &resource_id, sent).await,
        Err(answer) => *answer,
    }
}

/// Add the file an upload brings to a resource, and answer what it holds.
async fn added(archivist: &Archivist, resource_id: &str, sent: Sent) -> Response {
    let no_resource = || {
        error(
            StatusCode::NOT_FOUND,
            &archivist_messages_http_representation_no_resource(),
        )
    };
    if !ids::is_safe(resource_id) {
        return no_resource();
    }
    let _resource = archivist.resources.hold(resource_id).await;
    let view = match archivist.held_view(resource_id) {
        Ok(Some(view)) => view,
        Ok(None) => return no_resource(),
        Err(refusal) => return unaddable(refusal.into()),
    };
    let Some(form) = Form::read(sent.request).await else {
        return bad(archivist_messages_http_representation_not_multipart());
    };
    let rel = form.fields.get(RepresentationUploadField::Rel.name());
    if rel.is_some_and(|rel| rel == RepresentationRel::AnchoredText.as_str()) {
        return text_added(archivist, resource_id, &sent.principal, view, form).await;
    }
    let (file, mut fields) = match form.held_to("RepresentationUpload") {
        Ok(held) => held,
        Err(problems) => return bad(problems),
    };
    // A text left blank is as one not sent. A blank instrument is kept, and refused: it is no list.
    let instrument = RepresentationUploadField::Instrument.name();
    fields.retain(|name, value| name == instrument || !value.is_empty());
    let addition = match Addition::new(archivist, &json!(fields), file) {
        Ok(addition) => addition,
        Err(why) => return unaddable(why),
    };
    let _place = archivist.places.hold(addition.place().key()).await;
    let _files = archivist.files.read().await;
    match add(archivist, &sent.principal, resource_id, view, addition).await {
        Ok(representation) => json_reply(
            StatusCode::OK,
            &AddRepresentationResponse { representation },
        ),
        Err(why) => unaddable(why),
    }
}

/// Give a content of a resource the anchored text that `form` is, which
/// `principal` sent, and answer it. The caller holds the resource, whose view is
/// `view`.
async fn text_added(
    archivist: &Archivist,
    resource_id: &str,
    principal: &str,
    view: Object,
    form: Form,
) -> Response {
    let stated = Value::Object(form.as_an_object());
    let (bytes, fields) = match form.held_to("AnchoredTextUpload") {
        Ok(held) => held,
        Err(problems) => return bad(problems),
    };
    let AnchoredTextUpload {
        // The schema admits one of each.
        format: _,
        rel: _,
        content_checksum,
        replaces,
        job_id,
        attempt,
        language,
        instrument: _,
        file: _,
    } = match xynolog::read_as(stated) {
        Ok(stated) => stated,
        Err(problems) => return bad(problems),
    };
    let instrument = match made_with(&fields, AnchoredTextUploadField::Instrument.name()) {
        Ok(instrument) => instrument,
        Err(why) => return bad(why),
    };
    let attempt = match attempt.as_deref().map(attempt_in).transpose() {
        Ok(attempt) => attempt,
        Err(why) => return bad(why),
    };
    let job = match ForJob::named(job_id, attempt) {
        Ok(job) => job,
        Err(why) => return text_unfit(&why),
    };
    let sent = SentText {
        bytes,
        content_checksum,
        replaces,
        job,
        language,
        instrument,
    };
    let _files = archivist.files.read().await;
    match anchored::add(archivist, principal, resource_id, view, sent).await {
        Ok(representation) => json_reply(
            StatusCode::OK,
            &AddRepresentationResponse { representation },
        ),
        Err(NoTextAdded::ForItsJob(why)) => text_unfit(&why),
        Err(NoTextAdded::Unfit(why)) => bad(why),
        Err(NoTextAdded::Replaced(why)) => error(StatusCode::CONFLICT, &why),
        Err(NoTextAdded::Failed(refusal)) => unaddable(Unaddable::Failed(refusal)),
    }
}

/// The refusal of an anchored text that is not one its sender may add for its job.
fn text_unfit(why: &Unfit) -> Response {
    let status = match why {
        Unfit::Unassigned { .. } | Unfit::HeldBy { .. } | Unfit::NotOpen { .. } => {
            StatusCode::PRECONDITION_FAILED
        }
        _ => StatusCode::BAD_REQUEST,
    };
    error(status, &why.of_a_text())
}

/// What the field `instrument` of an upload says it was made with. A blank one is
/// refused: it is no list.
fn made_with(
    fields: &HashMap<String, String>,
    instrument: &str,
) -> Result<Option<Vec<Instrument>>, String> {
    let sent = fields.get(instrument);
    sent.map(|sent| said_made_with(sent)).transpose()
}

async fn put_message(
    State(surface): Shared,
    Path((conversation_id, turn_id)): Path<(String, String)>,
    request: Request,
) -> Response {
    let refusals = UploadRefusals {
        unattributed: archivist_messages_http_message_unattributed,
        not_multipart: archivist_messages_http_message_not_multipart,
    };
    match Attributed::take(&surface, request, &refusals).await {
        Ok(sent) => said(&surface.archivist, &conversation_id, &turn_id, sent).await,
        Err(answer) => *answer,
    }
}

/// Add the message an upload is to a conversation, as the turn it names, and
/// answer the message's resource.
async fn said(
    archivist: &Archivist,
    conversation_id: &str,
    turn_id: &str,
    sent: Attributed,
) -> Response {
    let Some(form) = Form::read(sent.request).await else {
        return bad(archivist_messages_http_message_not_multipart());
    };
    let stated = Value::Object(form.as_an_object());
    let (bytes, fields) = match form.held_to("MessageUpload") {
        Ok(held) => held,
        Err(problems) => return bad(problems),
    };
    let MessageUpload {
        name,
        file: _,
        format,
        prior_turn_id,
        run_id,
        instrument: _,
    } = match xynolog::read_as(stated) {
        Ok(stated) => stated,
        Err(problems) => return bad(problems),
    };
    let instrument = match made_with(&fields, MessageUploadField::Instrument.name()) {
        Ok(instrument) => instrument,
        Err(why) => return bad(why),
    };
    if let Err(why) = refuse_unsendable(&format) {
        return bad(why);
    }
    let base = base_media_type(&format);
    if capabilities_of(&base).is_none() {
        return bad(archivist_messages_http_message_unsupported_media(&base));
    }
    if anchored::is_its_media_type(&base) {
        return bad(archivist_messages_http_message_anchored_text_type(&base));
    }
    let not_an_id = |name| bad(archivist_messages_http_message_not_an_id(name));
    let Ok(conversation_id) = ConversationId::new(conversation_id) else {
        return not_an_id("conversationId");
    };
    let Ok(turn_id) = TurnId::new(turn_id) else {
        return not_an_id("turnId");
    };
    let message = Message {
        conversation_id,
        turn_id: turn_id.clone(),
        prior_turn_id,
        run_id,
        name,
        format: ContentFormat(format),
        bytes,
        instrument,
    };
    match conversations::put_message(archivist, &sent.principal, message).await {
        Ok(resource_id) => json_reply(StatusCode::OK, &CreateResourceResponse { resource_id }),
        Err(NotAdded::Another) => error(
            StatusCode::UNPROCESSABLE_ENTITY,
            &archivist_messages_http_message_another(&turn_id),
        ),
        Err(NotAdded::Misplaced(refusal)) => error(
            StatusCode::CONFLICT,
            &archivist_messages_http_message_misplaced(&refusal.message),
        ),
        Err(NotAdded::Failed(refusal)) => {
            xynolog_logging::warn(
                "Message not added",
                json!({ "component": "archivist", "error": refusal.message }),
            );
            error(
                StatusCode::INTERNAL_SERVER_ERROR,
                &archivist_messages_http_message_refused(&refusal.message),
            )
        }
    }
}

async fn put_given_text(State(surface): Shared, request: Request) -> Response {
    let refusals = UploadRefusals {
        unattributed: archivist_messages_http_given_unattributed,
        not_multipart: archivist_messages_http_given_not_multipart,
    };
    match Attributed::take(&surface, request, &refusals).await {
        Ok(sent) => given(&surface.archivist, sent).await,
        Err(answer) => *answer,
    }
}

/// Keep the text an upload is, and answer the resource that holds it.
async fn given(archivist: &Archivist, sent: Attributed) -> Response {
    let Some(form) = Form::read(sent.request).await else {
        return bad(archivist_messages_http_given_not_multipart());
    };
    let stated = Value::Object(form.as_an_object());
    let bytes = match form.held_to("GivenTextUpload") {
        Ok((bytes, _)) => bytes,
        Err(problems) => return bad(problems),
    };
    let GivenTextUpload { made_as, file: _ } = match xynolog::read_as(stated) {
        Ok(stated) => stated,
        Err(problems) => return bad(problems),
    };
    let text = match GivenText::of(made_as, bytes) {
        Ok(text) => text,
        Err(NoText::Unread) => return bad(archivist_messages_http_given_no_text()),
        Err(NoText::NotJson) => return bad(archivist_messages_http_given_not_json()),
    };
    match conversations::keep_given_text(archivist, &sent.principal, text).await {
        Ok(resource_id) => json_reply(StatusCode::OK, &CreateResourceResponse { resource_id }),
        Err(NotKept::MadeOtherwise(made_as)) => error(
            StatusCode::UNPROCESSABLE_ENTITY,
            &archivist_messages_http_given_made_otherwise(made_as.as_str()),
        ),
        Err(NotKept::Failed(refusal)) => {
            xynolog_logging::warn(
                "Given text not kept",
                json!({ "component": "archivist", "error": refusal.message }),
            );
            error(
                StatusCode::INTERNAL_SERVER_ERROR,
                &archivist_messages_http_given_refused(&refusal.message),
            )
        }
    }
}

pub fn router(surface: Arc<Surface>) -> Router {
    Router::new()
        .route("/health", get(health))
        .route("/events", get(streams))
        .route("/events/resources/{resourceId}", get(resource_events))
        .route("/events/vocabulary", get(vocabulary_events))
        .route("/events/principals/{principalDid}", get(principal_events))
        .route(
            "/events/conversations/{conversationId}",
            get(conversation_events),
        )
        .route("/resources", post(upload))
        .route("/resources/{id}/representations", post(add_representation))
        .route("/resources/{id}/content", get(content))
        .route("/resources/{id}/annotations", get(annotations))
        .route("/conversations/{conversationId}", get(conversation))
        .route(
            "/conversations/{conversationId}/runs/{runId}",
            get(conversation_run),
        )
        .route(
            "/conversations/{conversationId}/turns/{turnId}",
            put(put_message),
        )
        .route("/given-texts", post(put_given_text))
        .fallback(not_found)
        .method_not_allowed_fallback(not_found)
        .layer(DefaultBodyLimit::disable())
        .with_state(surface)
}

#[cfg(test)]
mod tests;
