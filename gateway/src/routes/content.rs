//! Bytes in and out, through the Archivist: an upload, of a resource, of one
//! more file for one, of a message or of a text a model is given, is
//! forwarded to it whole; the pipe serves the representation it chose, its
//! bytes verbatim and never transcoded, or its description of the resource;
//! and a conversation and a run of one are its answers, passed through unread.

use crate::app::App;
use crate::archivist::Upload;
use crate::http::{
    ApiError, Authenticated, ConversationPath, MediaOrBearer, ResourcePath, RunPath, TurnPath,
    idempotency_key, json_response,
};
use crate::principal::Principal;
use axum::body::Body;
use axum::extract::{Query, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::Response;
use futures::StreamExt;
use opentelemetry::KeyValue;
use opentelemetry::trace::SpanKind;
use serde_json::{Map, Value, json};
use std::collections::HashMap;
use std::ops::RangeInclusive;
use std::sync::Arc;
use xynolog::bus_log::bus_log;
use xynolog::types::{
    CreateResourceResponse, RepresentationNotFoundCode, ResourceId,
    ServiceTelemetryLogLinesBusOpsItem,
};

fn caller_trace(headers: &HeaderMap) -> opentelemetry::Context {
    let get = |name: &str| headers.get(name).and_then(|v| v.to_str().ok());
    xynolog::trace::continued(get("traceparent"), get("tracestate"))
}

/// What tells the Archivist that an upload is one it has.
enum ToldBy {
    /// Its `Idempotency-Key`, of one of these lengths.
    Key(&'static RangeInclusive<usize>),
    /// Its path or its bytes. It has no key: the operation takes none.
    Itself,
}

/// Forward an upload of `principal`'s by `send`. An upload the Archivist took
/// is a write, so the principal making it is named on the record.
async fn forwarded<T>(
    app: &App,
    principal: &Principal,
    headers: &HeaderMap,
    told_by: ToldBy,
    body: Body,
    send: impl AsyncFnOnce(Body, Upload<'_>) -> Result<T, ApiError>,
) -> Result<T, ApiError> {
    let key = match told_by {
        ToldBy::Key(lengths) => match idempotency_key(headers, lengths) {
            Ok(key) => Some(key),
            Err(refusal) => return Err(once_sent(body, refusal).await),
        },
        ToldBy::Itself => None,
    };
    let upload = Upload {
        content_type: headers
            .get(header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or_default(),
        principal: &principal.did,
        key,
    };
    let answer = xynolog_telemetry::in_span(
        "content.put.server".to_owned(),
        SpanKind::Server,
        Vec::new(),
        caller_trace(headers),
        send(body, upload),
    )
    .await?;
    if let Err(unavailable) =
        crate::routes::bus::publish_profile(app.bus.plane.as_ref(), principal).await
    {
        xynolog_logging::warn(
            "[bus PROFILE-DROPPED] the signal plane could not carry an uploader's name",
            json!({ "component": "bus", "did": principal.did, "error": unavailable.to_string() }),
        );
    }
    Ok(answer)
}

/// `POST /resources`: the multipart body goes to the Archivist untouched,
/// naming the uploader, with the upload's key, which the Archivist answers a
/// repeat by; 202 with the id it recorded.
pub async fn upload(
    State(app): State<Arc<App>>,
    Authenticated(principal): Authenticated,
    headers: HeaderMap,
    body: Body,
) -> Result<Response, ApiError> {
    let resource_id = forwarded(
        &app,
        &principal,
        &headers,
        ToldBy::Key(&crate::limits::limits().upload_key_length),
        body,
        async |body, upload| app.archivist.record_upload(body, upload).await,
    )
    .await?;
    Ok(recorded(resource_id))
}

/// 202, with the id of the resource an upload is.
fn recorded(resource_id: ResourceId) -> Response {
    json_response(
        StatusCode::ACCEPTED,
        &CreateResourceResponse { resource_id },
    )
}

/// `POST /resources/{id}/representations`: the multipart body goes to the
/// Archivist untouched, naming the uploader; 202 with the representation the
/// resource holds of it.
pub async fn add_representation(
    State(app): State<Arc<App>>,
    Authenticated(principal): Authenticated,
    resource: Result<ResourcePath, ApiError>,
    headers: HeaderMap,
    body: Body,
) -> Result<Response, ApiError> {
    let ResourcePath(id) = match resource {
        Ok(resource) => resource,
        Err(refusal) => return Err(once_sent(body, refusal).await),
    };
    let added = forwarded(
        &app,
        &principal,
        &headers,
        ToldBy::Key(&crate::limits::limits().representation_key_length),
        body,
        async |body, upload| app.archivist.add_representation(&id, body, upload).await,
    )
    .await?;
    Ok(json_response(StatusCode::ACCEPTED, &added))
}

/// `PUT /conversations/{conversationId}/turns/{turnId}`: the multipart body
/// goes to the Archivist untouched, naming the sender; 202 with the id of the
/// resource the message is.
pub async fn put_message(
    State(app): State<Arc<App>>,
    Authenticated(principal): Authenticated,
    turn: Result<TurnPath, ApiError>,
    headers: HeaderMap,
    body: Body,
) -> Result<Response, ApiError> {
    let TurnPath(conversation_id, turn_id) = match turn {
        Ok(turn) => turn,
        Err(refusal) => return Err(once_sent(body, refusal).await),
    };
    let resource_id = forwarded(
        &app,
        &principal,
        &headers,
        ToldBy::Itself,
        body,
        async |body, upload| {
            app.archivist
                .put_message(&conversation_id, &turn_id, body, upload)
                .await
        },
    )
    .await?;
    Ok(recorded(resource_id))
}

/// `POST /given-texts`: the multipart body goes to the Archivist untouched,
/// naming the sender; 202 with the id of the resource that holds the text.
pub async fn put_given_text(
    State(app): State<Arc<App>>,
    Authenticated(principal): Authenticated,
    headers: HeaderMap,
    body: Body,
) -> Result<Response, ApiError> {
    let resource_id = forwarded(
        &app,
        &principal,
        &headers,
        ToldBy::Itself,
        body,
        async |body, upload| app.archivist.put_given_text(body, upload).await,
    )
    .await?;
    Ok(recorded(resource_id))
}

/// `refusal`, answered once the whole upload has arrived. A client still
/// sending its file when the answer closes the connection is reset, and
/// reads no answer. Nothing of the body is kept.
async fn once_sent(body: Body, refusal: ApiError) -> ApiError {
    let mut data = body.into_data_stream();
    while let Some(Ok(_)) = data.next().await {}
    refusal
}

/// The lines of `name` among `headers`, as the one list they are.
fn said(headers: &HeaderMap, name: header::HeaderName) -> Option<String> {
    let lines: Vec<_> = headers
        .get_all(name)
        .iter()
        .map(|line| String::from_utf8_lossy(line.as_bytes()))
        .collect();
    (!lines.is_empty()).then(|| lines.join(", "))
}

/// What the Archivist answers a read of a resource with. A representation that
/// `checksum` names does not change, so the reader's own cache may keep it.
/// What an `Accept` chooses may be another by the next read.
async fn chosen(
    app: &App,
    id: &ResourceId,
    query: &HashMap<String, String>,
    headers: &HeaderMap,
) -> Result<Response, ApiError> {
    let checksum = query.get("checksum").map(String::as_str);
    let mut response = xynolog_telemetry::in_span(
        "content.get.server".to_owned(),
        SpanKind::Server,
        vec![KeyValue::new("resource.id", id.to_string())],
        caller_trace(headers),
        async {
            let mut read = Map::from_iter([("resourceId".to_owned(), json!(id))]);
            if let Some(checksum) = checksum {
                read.insert("checksum".to_owned(), json!(checksum));
            } else if let Some(accept) = said(headers, header::ACCEPT) {
                read.insert("accept".to_owned(), json!(accept));
            }
            if let Some(range) = said(headers, header::RANGE) {
                read.insert("range".to_owned(), json!(range));
            }
            bus_log(
                ServiceTelemetryLogLinesBusOpsItem::GET,
                "content",
                &Value::Object(read),
                None,
                None,
                xynolog::trace::active_trace().as_ref(),
            );
            app.archivist.content(id, checksum, headers).await
        },
    )
    .await?;
    if !response.status().is_success() {
        return Ok(response);
    }
    let kept = match checksum {
        Some(_) => "private, max-age=31536000, immutable",
        None => "private, no-cache",
    };
    response
        .headers_mut()
        .insert(header::CACHE_CONTROL, HeaderValue::from_static(kept));
    Ok(response)
}

/// `GET /resources/{id}`: the representation the query's `checksum` names, or
/// the one the read's `Accept` prefers, the whole or the range that the read
/// asks for; or the resource's description, where the `Accept` names its type.
pub async fn pipe(
    State(app): State<Arc<App>>,
    Authenticated(_): Authenticated,
    ResourcePath(id): ResourcePath,
    Query(query): Query<HashMap<String, String>>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    chosen(&app, &id, &query, &headers).await
}

/// `GET /api/resources/{id}`: the same, to a bearer or to the media token of
/// the file the query's `checksum` names.
pub async fn media_pipe(
    State(app): State<Arc<App>>,
    _access: MediaOrBearer,
    ResourcePath(id): ResourcePath,
    Query(query): Query<HashMap<String, String>>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    chosen(&app, &id, &query, &headers).await
}

/// `GET /resources/{id}/annotations`: the Archivist's answer, as it arrives.
/// Annotations change: never cached.
pub async fn annotations(
    State(app): State<Arc<App>>,
    Authenticated(_): Authenticated,
    ResourcePath(id): ResourcePath,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    use opentelemetry::context::FutureExt;
    let held = app
        .archivist
        .annotations(&id)
        .with_context(caller_trace(&headers))
        .await?;
    let Some(body) = held else {
        return Err(ApiError::not_held(RepresentationNotFoundCode::Resource));
    };
    Ok(live(body))
}

/// The Archivist's JSON `body`, of what changes: never cached.
fn live(body: Body) -> Response {
    let mut response = Response::new(body);
    let out = response.headers_mut();
    out.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    out.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    response
}

/// `GET /conversations/{conversationId}`: the Archivist's answer, as it
/// arrives.
pub async fn conversation(
    State(app): State<Arc<App>>,
    Authenticated(_): Authenticated,
    ConversationPath(id): ConversationPath,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    use opentelemetry::context::FutureExt;
    let held = app.archivist.conversation(&id, None);
    Ok(live(held.with_context(caller_trace(&headers)).await?))
}

/// `GET /conversations/{conversationId}/runs/{runId}`: the Archivist's
/// answer, as it arrives.
pub async fn conversation_run(
    State(app): State<Arc<App>>,
    Authenticated(_): Authenticated,
    RunPath(id, run_id): RunPath,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    use opentelemetry::context::FutureExt;
    let held = app.archivist.conversation(&id, Some(&run_id));
    Ok(live(held.with_context(caller_trace(&headers)).await?))
}
