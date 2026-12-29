//! The commands the Archivist records: each checks what it is told, appends
//! what it stands for, and answers what its reply carries.

use std::collections::HashSet;

use crate::archivist::{
    Archivist, CloneToken, Refusal, display, event, event_payload, locked, read_as, recorded, text,
};
use crate::conversations::made_as;
use crate::jobs::{Admitted, ForJob, NotWritten, Unfit, Writes, admitted};
use crate::representations::{is_held, refuse_unsendable};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use xynolog::Held;
use xynolog::annotations::annotation_of_resource;
use xynolog::channels::{
    BindUpdateBody, Channel, Empty, FrameAddEntityType, FrameAddTagSchema, FrameEntityTypeAdded,
    FrameTagSchemaAdded, MarkAdded, MarkArchive, MarkArchived, MarkBodyUpdated, MarkCommit,
    MarkCreateRequest, MarkDelete, MarkEntityTagAdded, MarkEntityTagRemoved, MarkRemoved,
    MarkUnarchive, MarkUnarchived, MarkUpdateBody, MarkUpdateEntityTypes, PrincipalProfile,
    PrincipalProfiled, Response, YieldCloneCreate, YieldClonePersist, YieldCloneResourceRequested,
    YieldCloneTokenRequested, YieldCloned, YieldCreate, YieldCreated, YieldUpdate, YieldUpdated,
};
use xynolog::media_types::{AnchoringModel, capabilities_of};
use xynolog::service_texts::{
    archivist_messages_refusals_annotation_elsewhere,
    archivist_messages_refusals_annotation_with_provenance,
    archivist_messages_refusals_clone_content_not_found,
    archivist_messages_refusals_clone_source_not_found, archivist_messages_refusals_content_fixed,
    archivist_messages_refusals_entity_type_not_registered,
    archivist_messages_refusals_invalid_token, archivist_messages_refusals_not_annotatable,
    archivist_messages_refusals_storage_uri_taken, archivist_messages_refusals_token_expired,
    archivist_messages_refusals_token_source_not_found,
    archivist_messages_refusals_update_not_the_display,
};
use xynolog::types::{
    Annotation, AnnotationBodies, AnnotationBody, AnnotationContext, AnnotationId,
    AnnotationTargetValue, AnnotationType, BindBodyUpdated, BodyPurpose,
    CloneResourceWithTokenResponse, CreateAnnotationRequest, FrameAddOk, FrameAddOkResponse,
    GetResourceByTokenResponse, Instrument, JobId, MarkCommitOk, MarkCommitOkResponse,
    MarkCreateOk, MarkCreateOkResponse, MarkDeleteOk, MarkDeleteOkResponse, Motivation,
    OneOrMoreAgents, ResourceClonedPayload, ResourceCreatedPayload,
    ResourceCreatedPayloadGeneratedFrom, ResourceId, ResourceUpdatedPayload, SpecificResource,
    YieldCloneCreated, YieldClonePersistOk, YieldCreateOk, YieldUpdateOk, YieldedResource,
};
use xynolog_archivist_record::agents::attribution;
use xynolog_archivist_record::log::{self, Events};
use xynolog_archivist_record::record::Record;
use xynolog_archivist_record::{Object, ids};
use xynolog_core::ids::resource_of_job;

/// Who sent a command: the DID the gateway stamped it with.
pub fn sender<'a>(channel: &str, command: &'a Object) -> Result<&'a str, Refusal> {
    text(command, "_userId")
        .ok_or_else(|| Refusal::from(format!("{channel} missing _userId (gateway injection)")))
}

fn required<'a>(channel: &str, command: &'a Object, key: &str) -> Result<&'a str, Refusal> {
    text(command, key).ok_or_else(|| Refusal::from(format!("{channel} missing {key}")))
}

/// The member `key` of what was sent on `channel`, read as the type Protocol
/// states it is, or none where it is absent or null.
fn member<T: Held + DeserializeOwned>(
    channel: &str,
    sent: &Object,
    key: &str,
) -> Result<Option<T>, Refusal> {
    sent.get(key)
        .filter(|value| !value.is_null())
        .map(|value| {
            xynolog::read_as(value.clone())
                .map_err(|fault| Refusal::from(format!("{channel} {key} is refused: {fault}")))
        })
        .transpose()
}

/// The member `key` of what was sent on `channel`, which Protocol requires.
fn member_required<T: Held + DeserializeOwned>(
    channel: &str,
    sent: &Object,
    key: &str,
) -> Result<T, Refusal> {
    member(channel, sent, key)?.ok_or_else(|| Refusal::from(format!("{channel} missing {key}")))
}

/// What the sender of `command` says they did it with, when they say. It is
/// their own word, and each event the command appends has it.
fn instrument_of(channel: &str, command: &Object) -> Result<Option<Vec<Instrument>>, Refusal> {
    member(channel, command, "instrument")
}

/// Copy a field a command may leave out.
fn carry(into: &mut Object, key: &str, from: Option<&Value>) {
    if let Some(value) = from.filter(|v| !v.is_null()) {
        into.insert(key.into(), value.clone());
    }
}

/// The job that `command`, sent on `channel`, is for, if it is for one.
fn for_job(channel: &str, command: &Object) -> Result<Option<ForJob>, NotWritten> {
    let job_id = member(channel, command, "jobId")?;
    let attempt = member(channel, command, "attempt")?;
    Ok(ForJob::named(job_id, attempt)?)
}

/// The id of the resource that `command` makes, where it is for a job: whoever
/// sends it, and in whichever attempt.
pub fn named_by_its_job(command: &Object) -> Option<ResourceId> {
    let job_id = JobId::new(text(command, "jobId")?).ok()?;
    Some(resource_of_job(&job_id))
}

/// What a `yield:create` must pass before anything is recorded for it, and
/// who the resource it records is for.
struct Creating<'a> {
    user: &'a str,
    instrument: Option<Vec<Instrument>>,
    uri: &'a str,
    job: Option<ForJob>,
    source_resource: Option<&'a str>,
    source_annotation: Option<&'a str>,
    requester: String,
}

fn creating<'a>(
    archivist: &Archivist,
    record: &mut Record,
    command: &'a Object,
) -> Result<Creating<'a>, NotWritten> {
    const CHANNEL: &str = YieldCreate::NAME;
    let user = sender(CHANNEL, command)?;
    let instrument = instrument_of(CHANNEL, command)?;
    let job = for_job(CHANNEL, command)?;
    let source = command.get("generatedFrom").and_then(Value::as_object);
    let source_resource = source.and_then(|s| text(s, "resourceId"));
    let source_annotation = source.and_then(|s| text(s, "annotationId"));
    let requester = match &job {
        Some(job) => {
            let source = source_resource.ok_or(Unfit::Sourceless)?;
            let writes = Writes::Resource {
                annotation: source_annotation,
            };
            admitted(record, job, user, source, writes)?
                .requester
                .to_string()
        }
        None => user.to_owned(),
    };
    if let Some((source, _)) = source_resource.zip(source_annotation)
        && !record.holds(source)?
    {
        return Err(Refusal::resource_not_found().into());
    }
    refuse_unsendable(required(CHANNEL, command, "format")?)?;
    let uri = required(CHANNEL, command, "storageUri")?;
    archivist.content.resolve_sent(uri)?;
    Ok(Creating {
        user,
        instrument,
        uri,
        job,
        source_resource,
        source_annotation,
        requester,
    })
}

/// What `yield:created` records of `command`, whose content's checksum is
/// `checksum`.
fn created(
    command: &Object,
    creating: &Creating,
    checksum: &str,
) -> Result<ResourceCreatedPayload, Refusal> {
    const CHANNEL: &str = YieldCreate::NAME;
    let derived = attribution(&creating.requester, creating.user);
    let generated_from = match creating.source_resource {
        Some(resource) => Some(ResourceCreatedPayloadGeneratedFrom {
            resource_id: ResourceId::new(resource)?,
            annotation_id: creating
                .source_annotation
                .map(AnnotationId::new)
                .transpose()?,
        }),
        None => None,
    };
    Ok(ResourceCreatedPayload {
        name: member_required(CHANNEL, command, "name")?,
        format: member_required(CHANNEL, command, "format")?,
        content_checksum: checksum.to_owned(),
        content_byte_size: member(CHANNEL, command, "byteSize")?,
        entity_types: Some(member(CHANNEL, command, "entityTypes")?.unwrap_or_default()),
        storage_uri: Some(creating.uri.to_owned()),
        language: text(command, "language").map(str::to_owned),
        is_draft: Some(member(CHANNEL, command, "isDraft")?.unwrap_or(false)),
        job_id: creating.job.as_ref().map(|job| job.job_id.clone()),
        generated_from,
        generation_prompt: member(CHANNEL, command, "generationPrompt")?,
        originated_from: member(CHANNEL, command, "originatedFrom")?,
        made_as: None,
        generator: derived.generator,
        creator: derived.creator,
        was_attributed_to: OneOrMoreAgents::List(derived.was_attributed_to),
    })
}

/// The link to a new resource from what it was made from.
struct Link<'a> {
    /// The resource whose log it is in.
    from: &'a str,
    to: &'a ResourceId,
    event: Object,
}

/// The link that the resource `made` is to have: from the annotation it was made
/// for, or, for a job about none, from the resource it was made from.
fn link<'a>(creating: &Creating<'a>, made: &'a ResourceId) -> Result<Option<Link<'a>>, Refusal> {
    let Some(from) = creating.source_resource else {
        return Ok(None);
    };
    let instrument = creating.instrument.as_deref();
    let to_it = AnnotationBody::SpecificResource(SpecificResource {
        purpose: Some(BodyPurpose::Linking),
        ..SpecificResource::new(made.clone())
    });
    let event = match (creating.source_annotation, &creating.job) {
        (Some(annotation), _) => {
            let mut added = Object::new();
            added.insert("annotationId".into(), json!(annotation));
            let operations = json!([{ "op": "add", "item": to_it }]);
            added.insert("operations".into(), operations);
            event(
                MarkBodyUpdated::NAME,
                Some(from),
                creating.user,
                instrument,
                added,
            )
        }
        (None, Some(job)) => {
            let body = Some(AnnotationBodies::AnnotationBody(to_it));
            let source = ResourceId::new(from)?;
            let annotation = annotation_of_resource(&source, Motivation::Linking, body);
            Adding {
                channel: YieldCreate::NAME,
                resource_id: from,
                user: creating.user,
                requester: &creating.requester,
                job_id: Some(&job.job_id),
                instrument,
            }
            .event(&as_object(&annotation))?
        }
        (None, None) => return Ok(None),
    };
    Ok(Some(Link {
        from,
        to: made,
        event,
    }))
}

impl Link<'_> {
    /// Whether `recorded` is this link, by whatever moment and with whatever else.
    fn is(&self, recorded: &Object) -> bool {
        if recorded.get("type") != self.event.get("type") {
            return false;
        }
        let said = |member: &str| (&recorded["payload"][member], &self.event["payload"][member]);
        match self.event["type"].as_str() {
            Some(MarkAdded::NAME) => {
                let (there, ours) = said("annotation");
                there["id"] == ours["id"]
            }
            _ => {
                let (there, ours) = said("annotationId");
                let links = |operation: &Value| {
                    operation["op"] == "add" && operation["item"]["source"] == self.to.as_str()
                };
                there == ours
                    && recorded["payload"]["operations"]
                        .as_array()
                        .is_some_and(|operations| operations.iter().any(links))
            }
        }
    }

    /// Whether the log has it, whoever has removed it since.
    fn is_recorded(&self, record: &mut Record) -> Result<bool, Refusal> {
        Ok(record.ask_resource_to_append(self.from, |events| {
            for event in events {
                if self.is(&event?) {
                    return Ok(true);
                }
            }
            Ok(false)
        })?)
    }
}

/// Refuse an upload whose resource the record would refuse whatever its files
/// are: for its sender or the job it cites, or for its clone token.
pub fn refuse_unrecordable(
    archivist: &Archivist,
    command: &Object,
    is_clone: bool,
) -> Result<(), NotWritten> {
    if is_clone {
        Ok(copying(archivist, command).map(drop)?)
    } else {
        archivist.holding(|record| creating(archivist, record, command).map(drop))
    }
}

/// Refuse a new resource the place `uri` names, when a resource holds it. The
/// caller holds the place, so that none is given it meanwhile.
fn refuse_if_held(archivist: &Archivist, uri: &str) -> Result<(), Refusal> {
    match is_held(archivist, uri)? {
        true => Err(archivist_messages_refusals_storage_uri_taken(uri).into()),
        false => Ok(()),
    }
}

/// `yield:create`: record, as `resource_id`, a resource whose content is in
/// the working tree, and link it from what it was made from. For a job that has
/// made its resource by this very command, nothing is recorded but a link that is
/// missing. The caller holds the resource and the place.
pub async fn yield_create(
    archivist: &Archivist,
    command: &Object,
    resource_id: &str,
) -> Result<YieldCreateOk, NotWritten> {
    let resource_id = ResourceId::new(resource_id)?;
    let is_made = match archivist.events(&resource_id, Events::first)? {
        Some(made) => repeats(archivist, command, false, &made, &resource_id)?,
        None => {
            refuse_unrecordable(archivist, command, false)?;
            false
        }
    };
    if !is_made {
        let uri = required(YieldCreate::NAME, command, "storageUri")?;
        refuse_if_held(archivist, uri)?;
        let checksum = archivist
            .content
            .register(uri, text(command, "contentChecksum"))
            .await?;
        archivist.holding(|record| {
            let creating = creating(archivist, record, command)?;
            let payload = created(command, &creating, &checksum)?;
            let created = recorded::<YieldCreated>(
                Some(&resource_id),
                creating.user,
                creating.instrument.as_deref(),
                &payload,
            );
            let link = link(&creating, &resource_id)?;
            archivist.append_to(record, vec![created], |_| ())?;
            if let Some(link) = link {
                archivist.append_to(record, vec![link.event], |_| ())?;
            }
            Ok::<_, NotWritten>(())
        })?;
    }
    Ok(YieldCreateOk {
        response: YieldedResource { resource_id },
    })
}

/// What `yield:cloned` records of `command`, a copy of `parent` whose
/// content's checksum is `checksum`.
fn cloned(
    channel: &str,
    command: &Object,
    parent: &str,
    types: Vec<String>,
    checksum: &str,
) -> Result<ResourceClonedPayload, Refusal> {
    let user = sender(channel, command)?;
    let derived = attribution(user, user);
    Ok(ResourceClonedPayload {
        name: member_required(channel, command, "name")?,
        format: member_required(channel, command, "format")?,
        content_checksum: checksum.to_owned(),
        content_byte_size: member(channel, command, "byteSize")?,
        storage_uri: Some(required(channel, command, "storageUri")?.to_owned()),
        parent_resource_id: ResourceId::new(parent)?,
        entity_types: Some(types),
        language: text(command, "language").map(str::to_owned),
        generator: derived.generator,
        creator: derived.creator,
        was_attributed_to: OneOrMoreAgents::List(derived.was_attributed_to),
    })
}

/// Record, as `resource_id`, a copy of `parent` whose content is at the
/// command's URI.
async fn clone_persist_as(
    archivist: &Archivist,
    channel: &str,
    command: &Object,
    parent: &str,
    types: Vec<String>,
    resource_id: &str,
) -> Result<(), Refusal> {
    let user = sender(channel, command)?;
    let instrument = instrument_of(channel, command)?;
    refuse_unsendable(required(channel, command, "format")?)?;
    let uri = required(channel, command, "storageUri")?;
    archivist.content.resolve_sent(uri)?;
    refuse_if_held(archivist, uri)?;
    let checksum = archivist
        .content
        .register(uri, text(command, "contentChecksum"))
        .await?;
    let payload = cloned(channel, command, parent, types, &checksum)?;
    archivist.append(vec![recorded::<YieldCloned>(
        Some(resource_id),
        user,
        instrument.as_deref(),
        &payload,
    )])?;
    Ok(())
}

/// `yield:clone-persist`.
pub async fn yield_clone_persist(
    archivist: &Archivist,
    command: &Object,
) -> Result<YieldClonePersistOk, Refusal> {
    const CHANNEL: &str = YieldClonePersist::NAME;
    let parent = required(CHANNEL, command, "parentResourceId")?.to_owned();
    let resource_id = ResourceId::new(ids::mint())?;
    clone_persist_as(
        archivist,
        CHANNEL,
        command,
        &parent,
        member(CHANNEL, command, "entityTypes")?.unwrap_or_default(),
        &resource_id,
    )
    .await?;
    Ok(YieldClonePersistOk {
        response: YieldedResource { resource_id },
    })
}

/// `yield:update`: record new content for a resource.
pub async fn yield_update(
    archivist: &Archivist,
    command: &Object,
) -> Result<YieldUpdateOk, Refusal> {
    const CHANNEL: &str = YieldUpdate::NAME;
    let user = sender(CHANNEL, command)?;
    let instrument = instrument_of(CHANNEL, command)?;
    let resource_id = ResourceId::new(required(CHANNEL, command, "resourceId")?)?;
    let uri = required(CHANNEL, command, "storageUri")?;
    let view = archivist.held_view(&resource_id)?;
    if let Some(made_as) = view.as_ref().map(made_as).transpose()?.flatten() {
        return Err(
            archivist_messages_refusals_content_fixed(&resource_id, made_as.as_str()).into(),
        );
    }
    let place = archivist.content.resolve_sent(uri)?;
    let shown = view
        .as_ref()
        .and_then(display)
        .and_then(|display| text(display, "storageUri"))
        .and_then(|shown| archivist.content.resolve(shown).ok());
    if shown.as_ref() != Some(&place) {
        return Err(archivist_messages_refusals_update_not_the_display(uri).into());
    }
    drop(view);
    let checksum = archivist
        .content
        .register(uri, text(command, "contentChecksum"))
        .await?;
    let payload = ResourceUpdatedPayload {
        content_checksum: checksum,
        content_byte_size: member(CHANNEL, command, "byteSize")?,
    };
    archivist.append(vec![recorded::<YieldUpdated>(
        Some(&resource_id),
        user,
        instrument.as_deref(),
        &payload,
    )])?;
    Ok(YieldUpdateOk {
        response: YieldedResource { resource_id },
    })
}

/// The members of an annotation that the knowledge base sets, in the order one
/// that is sent with any of them is asked for each.
const SET_BY_THE_KNOWLEDGE_BASE: [&str; 4] =
    ["creator", "generator", "wasAttributedTo", "instrument"];

/// `annotation`, as the object an event holds it as.
fn as_object(annotation: &Annotation) -> Object {
    let Value::Object(annotation) =
        serde_json::to_value(annotation).expect("an annotation serializes")
    else {
        unreachable!("an annotation is an object")
    };
    annotation
}

/// How the annotations of a command are recorded.
struct Adding<'a> {
    channel: &'a str,
    resource_id: &'a str,
    user: &'a str,
    requester: &'a str,
    /// The job they are made for.
    job_id: Option<&'a JobId>,
    /// What the sender says they made them with: that is the event's to say, and
    /// the view shows it on the annotation.
    instrument: Option<&'a [Instrument]>,
}

impl Adding<'_> {
    /// The event that adds one annotation as sent, attributed to the requester and
    /// the sender.
    fn event(&self, annotation: &Object) -> Result<Object, Refusal> {
        let id = annotation
            .get("id")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if let Some(member) = SET_BY_THE_KNOWLEDGE_BASE
            .into_iter()
            .find(|member| annotation.contains_key(*member))
        {
            return Err(archivist_messages_refusals_annotation_with_provenance(
                self.channel,
                member,
                id,
            )
            .into());
        }
        let derived = attribution(self.requester, self.user);
        let mut annotation = annotation.clone();
        annotation.insert("creator".into(), json!(derived.creator));
        annotation.insert("generator".into(), json!(derived.generator));
        annotation.insert("wasAttributedTo".into(), json!(derived.was_attributed_to));
        let mut payload = Object::new();
        payload.insert("annotation".into(), Value::Object(annotation));
        if let Some(job_id) = self.job_id {
            payload.insert("jobId".into(), json!(job_id));
        }
        Ok(event(
            MarkAdded::NAME,
            Some(self.resource_id),
            self.user,
            self.instrument,
            payload,
        ))
    }
}

/// Refuse a command, sent on `channel` of `resource_id`, for an annotation whose
/// `target` is another resource.
fn refuse_elsewhere(channel: &str, resource_id: &str, target: &Value) -> Result<(), Refusal> {
    let source = match target {
        Value::String(source) => Some(source.as_str()),
        target => target["source"].as_str(),
    };
    match source {
        Some(source) if source == resource_id => Ok(()),
        Some(source) => {
            Err(
                archivist_messages_refusals_annotation_elsewhere(channel, source, resource_id)
                    .into(),
            )
        }
        None => {
            Err(format!("{channel} refused: an annotation names no resource it targets").into())
        }
    }
}

/// Refuse an annotation of the resource whose view is `view`, unless its content
/// is one that can be annotated.
fn refuse_unannotatable(view: Option<&Object>) -> Result<(), Refusal> {
    let Some(media_type) = view
        .and_then(display)
        .and_then(|display| text(display, "mediaType"))
    else {
        return Err(Refusal::resource_not_found());
    };
    match capabilities_of(media_type).is_some_and(|caps| caps.anchoring != AnchoringModel::None) {
        true => Ok(()),
        false => Err(archivist_messages_refusals_not_annotatable(media_type).into()),
    }
}

/// `mark:create-request`: assemble an annotation from its parts and record it.
pub async fn mark_create_request(
    archivist: &Archivist,
    command: &Object,
) -> Result<MarkCreateOk, Refusal> {
    const CHANNEL: &str = MarkCreateRequest::NAME;
    let Some(user) = text(command, "_userId") else {
        return Err("_userId is required (injected by bus gateway)".into());
    };
    let instrument = instrument_of(CHANNEL, command)?;
    let resource_id = ids::safe(required(CHANNEL, command, "resourceId")?)?;
    let job = for_job(CHANNEL, command).map_err(|why| why.of_a_command(CHANNEL))?;
    let request: CreateAnnotationRequest = member_required(CHANNEL, command, "request")?;
    refuse_elsewhere(CHANNEL, resource_id, &json!(request.target))?;

    let annotation_id = AnnotationId::new(ids::mint())?;
    let now = log::now();
    let annotation = Annotation {
        context: AnnotationContext::HttpWwwW3OrgNsAnnoJsonld,
        r#type: AnnotationType::Annotation,
        id: annotation_id.clone(),
        motivation: request.motivation,
        target: AnnotationTargetValue::AnnotationTarget(request.target),
        body: request.body,
        creator: None,
        created: now.clone(),
        modified: Some(now),
        generator: None,
        was_attributed_to: None,
        instrument: None,
    };
    archivist.holding(|record| {
        let requester = match &job {
            Some(job) => admitted(record, job, user, resource_id, Writes::Annotations)
                .map_err(|why| why.of_a_command(CHANNEL))?
                .requester
                .to_string(),
            None => user.to_owned(),
        };
        refuse_unannotatable(record.view(resource_id)?.as_ref())?;
        let added = Adding {
            channel: CHANNEL,
            resource_id,
            user,
            requester: &requester,
            job_id: job.as_ref().map(|job| &job.job_id),
            instrument: instrument.as_deref(),
        }
        .event(&as_object(&annotation))?;
        archivist.append_to(record, vec![added], |_| ())
    })?;
    Ok(MarkCreateOk {
        response: MarkCreateOkResponse { annotation_id },
    })
}

/// `mark:commit`: record a batch, each annotation once. One the resource holds
/// is passed over, and so is one somebody removed while the job it is for ran: a
/// holder sends a batch again when they hear nothing of it, and a retry may make
/// the same annotations, and neither brings back what was deleted meanwhile.
pub async fn mark_commit(archivist: &Archivist, command: &Object) -> Result<MarkCommitOk, Refusal> {
    const CHANNEL: &str = MarkCommit::NAME;
    let user = sender(CHANNEL, command)?;
    let instrument = instrument_of(CHANNEL, command)?;
    let resource_id = required(CHANNEL, command, "resourceId")?;
    let annotations: Vec<&Object> = command
        .get("annotations")
        .and_then(Value::as_array)
        .map(|sent| sent.iter().filter_map(Value::as_object).collect())
        .unwrap_or_default();
    let annotation_ids: Vec<AnnotationId> = annotations
        .iter()
        .filter_map(|a| a.get("id"))
        .map(|id| read_as(id.clone(), "an annotation's id"))
        .collect::<Result<_, _>>()?;
    for annotation in &annotations {
        let target = annotation.get("target").unwrap_or(&Value::Null);
        refuse_elsewhere(CHANNEL, resource_id, target)?;
    }
    let job = for_job(CHANNEL, command).map_err(|why| why.of_a_command(CHANNEL))?;
    // The record is held throughout: between two looks, somebody could remove an
    // annotation unseen, or the job end.
    archivist.holding(|record| {
        let (requester, mut passed_over) = match &job {
            Some(job) => {
                let Admitted { requester, on } =
                    admitted(record, job, user, resource_id, Writes::Annotations)
                        .map_err(|why| why.of_a_command(CHANNEL))?;
                (requester.to_string(), on.removed)
            }
            None => (user.to_owned(), HashSet::new()),
        };
        let view = record.view(resource_id)?;
        let held = view
            .as_ref()
            .and_then(|view| view["annotations"]["annotations"].as_array());
        passed_over.extend(
            held.into_iter()
                .flatten()
                .filter_map(|annotation| annotation["id"].as_str().map(str::to_owned)),
        );
        drop(view);
        let adding = Adding {
            channel: CHANNEL,
            resource_id,
            user,
            requester: &requester,
            job_id: job.as_ref().map(|job| &job.job_id),
            instrument: instrument.as_deref(),
        };
        let mut added = Vec::new();
        let all_added = annotations.iter().try_for_each(|annotation| {
            if let Some(id) = text(annotation, "id")
                && passed_over.insert(id.to_owned())
            {
                added.push(adding.event(annotation)?);
            }
            Ok::<_, Refusal>(())
        });
        // The annotations before one that is refused are recorded all the same.
        archivist.append_to(record, added, |_| ())?;
        all_added
    })?;
    Ok(MarkCommitOk {
        response: MarkCommitOkResponse {
            persisted: annotations.len() as u64,
            annotation_ids,
        },
    })
}

/// `mark:delete`.
pub async fn mark_delete(archivist: &Archivist, command: &Object) -> Result<MarkDeleteOk, Refusal> {
    const CHANNEL: &str = MarkDelete::NAME;
    let user = sender(CHANNEL, command)?;
    let instrument = instrument_of(CHANNEL, command)?;
    let resource_id = required(CHANNEL, command, "resourceId")?;
    let annotation_id = AnnotationId::new(required(CHANNEL, command, "annotationId")?)?;
    let mut payload = Object::new();
    carry(&mut payload, "annotationId", command.get("annotationId"));
    archivist.append(vec![event(
        MarkRemoved::NAME,
        Some(resource_id),
        user,
        instrument.as_deref(),
        payload,
    )])?;
    Ok(MarkDeleteOk {
        response: MarkDeleteOkResponse { annotation_id },
    })
}

/// Record the body operations of a command on `channel`, whose sender says
/// they did it with `instrument`.
fn update_body(
    archivist: &Archivist,
    channel: &str,
    command: &Object,
    instrument: Option<&[Instrument]>,
) -> Result<(), Refusal> {
    let Some(user) = text(command, "_userId") else {
        return Err("_userId is required (injected by bus gateway)".into());
    };
    let resource_id = required(channel, command, "resourceId")?;
    let mut payload = Object::new();
    carry(&mut payload, "annotationId", command.get("annotationId"));
    carry(&mut payload, "operations", command.get("operations"));
    archivist.append(vec![event(
        MarkBodyUpdated::NAME,
        Some(resource_id),
        user,
        instrument,
        payload,
    )])?;
    Ok(())
}

/// `mark:update-body`, which takes no instrument.
pub async fn mark_update_body(archivist: &Archivist, command: &Object) -> Result<(), Refusal> {
    update_body(archivist, MarkUpdateBody::NAME, command, None)
}

/// `bind:update-body`.
pub async fn bind_update_body(
    archivist: &Archivist,
    command: &Object,
) -> Result<BindBodyUpdated, Refusal> {
    const CHANNEL: &str = BindUpdateBody::NAME;
    let instrument = instrument_of(CHANNEL, command)?;
    update_body(archivist, CHANNEL, command, instrument.as_deref())?;
    Ok(BindBodyUpdated {})
}

/// Record an addition to the vocabulary, and answer whether it changed it.
fn added_to_the_vocabulary(archivist: &Archivist, event: Object) -> Result<FrameAddOk, Refusal> {
    let changed = archivist.append_unless_repeated(event)?;
    Ok(FrameAddOk {
        response: FrameAddOkResponse { changed },
    })
}

/// `frame:add-entity-type`.
pub async fn frame_add_entity_type(
    archivist: &Archivist,
    command: &Object,
) -> Result<FrameAddOk, Refusal> {
    const CHANNEL: &str = FrameAddEntityType::NAME;
    let user = sender(CHANNEL, command)?;
    let instrument = instrument_of(CHANNEL, command)?;
    let mut payload = Object::new();
    carry(&mut payload, "entityType", command.get("tag"));
    let added = event(
        FrameEntityTypeAdded::NAME,
        None,
        user,
        instrument.as_deref(),
        payload,
    );
    added_to_the_vocabulary(archivist, added)
}

/// `frame:add-tag-schema`.
pub async fn frame_add_tag_schema(
    archivist: &Archivist,
    command: &Object,
) -> Result<FrameAddOk, Refusal> {
    const CHANNEL: &str = FrameAddTagSchema::NAME;
    let user = sender(CHANNEL, command)?;
    let instrument = instrument_of(CHANNEL, command)?;
    let mut payload = Object::new();
    carry(&mut payload, "schema", command.get("schema"));
    let added = event(
        FrameTagSchemaAdded::NAME,
        None,
        user,
        instrument.as_deref(),
        payload,
    );
    added_to_the_vocabulary(archivist, added)
}

/// `mark:archive`: the resource's files stay where they are.
pub async fn mark_archive(archivist: &Archivist, command: &Object) -> Result<Empty, Refusal> {
    const CHANNEL: &str = MarkArchive::NAME;
    let user = sender(CHANNEL, command)?;
    let instrument = instrument_of(CHANNEL, command)?;
    let resource_id = required(CHANNEL, command, "resourceId")?;
    archivist.append(vec![event(
        MarkArchived::NAME,
        Some(resource_id),
        user,
        instrument.as_deref(),
        Object::new(),
    )])?;
    Ok(Empty {})
}

/// `mark:unarchive`.
pub async fn mark_unarchive(archivist: &Archivist, command: &Object) -> Result<Empty, Refusal> {
    const CHANNEL: &str = MarkUnarchive::NAME;
    let user = sender(CHANNEL, command)?;
    let instrument = instrument_of(CHANNEL, command)?;
    let resource_id = required(CHANNEL, command, "resourceId")?;
    archivist.append(vec![event(
        MarkUnarchived::NAME,
        Some(resource_id),
        user,
        instrument.as_deref(),
        Object::new(),
    )])?;
    Ok(Empty {})
}

/// `mark:update-entity-types`: add and remove what the two lists differ by.
pub async fn mark_update_entity_types(
    archivist: &Archivist,
    command: &Object,
) -> Result<Empty, Refusal> {
    const CHANNEL: &str = MarkUpdateEntityTypes::NAME;
    let user = sender(CHANNEL, command)?;
    let instrument = instrument_of(CHANNEL, command)?;
    let resource_id = required(CHANNEL, command, "resourceId")?;
    let list = |key: &str| -> Vec<Value> {
        command
            .get(key)
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default()
    };
    let (current, updated) = (list("currentEntityTypes"), list("updatedEntityTypes"));
    let added: Vec<&Value> = updated.iter().filter(|t| !current.contains(t)).collect();
    let removed: Vec<&Value> = current.iter().filter(|t| !updated.contains(t)).collect();
    if !added.is_empty() {
        let known = tokio::task::block_in_place(|| archivist.record().projections.entity_types())?;
        let unknown: Vec<&str> = added
            .iter()
            .filter(|t| !known.contains(t))
            .filter_map(|t| t.as_str())
            .collect();
        if !unknown.is_empty() {
            return Err(archivist_messages_refusals_entity_type_not_registered(
                &unknown.join(", "),
            )
            .into());
        }
    }
    let tagged = |kind: &str, entity_type: &Value| {
        let mut payload = Object::new();
        payload.insert("entityType".into(), entity_type.clone());
        event(
            kind,
            Some(resource_id),
            user,
            instrument.as_deref(),
            payload,
        )
    };
    let added = added.iter().map(|t| tagged(MarkEntityTagAdded::NAME, t));
    let removed = removed
        .iter()
        .map(|t| tagged(MarkEntityTagRemoved::NAME, t));
    archivist.append(added.chain(removed).collect())?;
    Ok(Empty {})
}

/// `principal:profile`: record what its sender is called, unless it is the
/// name last recorded of them. The gateway publishes it for a principal, by
/// the name their token carries. From one who is no principal, the knowledge
/// base itself among them, it is refused.
pub async fn principal_profile(archivist: &Archivist, command: &Object) -> Result<(), Refusal> {
    let user = sender(PrincipalProfile::NAME, command)?;
    let mut payload = Object::new();
    carry(&mut payload, "name", command.get("name"));
    archivist.append_unless_repeated(event(PrincipalProfiled::NAME, None, user, None, payload))?;
    Ok(())
}

// ── Clone tokens ──────────────────────────────────────────────────────────

/// How long a clone token lets its holder copy.
const TOKEN_LIFETIME: jiff::SignedDuration = jiff::SignedDuration::from_mins(15);

fn instant(at: jiff::Timestamp) -> String {
    format!("{at:.3}")
}

/// The resource a token names and when it expires. An expired token is
/// forgotten as it is refused.
fn token_of(archivist: &Archivist, token: &str) -> Result<(String, String), Refusal> {
    let mut tokens = locked(&archivist.tokens);
    let Some(held) = tokens.get(token) else {
        return Err(archivist_messages_refusals_invalid_token().into());
    };
    if jiff::Timestamp::now() > held.expires_at {
        tokens.remove(token);
        return Err(archivist_messages_refusals_token_expired().into());
    }
    Ok((held.resource_id.clone(), instant(held.expires_at)))
}

/// `yield:clone-token-requested`.
pub async fn clone_token(
    archivist: &Archivist,
    command: &Object,
) -> Result<Response<CloneResourceWithTokenResponse>, Refusal> {
    let resource_id = required(YieldCloneTokenRequested::NAME, command, "resourceId")?;
    let Some(view) = archivist.held_view(resource_id)? else {
        return Err(archivist_messages_refusals_clone_source_not_found().into());
    };
    let uri = display(&view)
        .and_then(|r| r.get("storageUri"))
        .and_then(Value::as_str);
    let there = match uri {
        Some(uri) => archivist.content.exists(uri).await?,
        None => false,
    };
    if !there {
        return Err(archivist_messages_refusals_clone_content_not_found().into());
    }
    let random: [u8; 16] = *uuid::Uuid::new_v4().as_bytes();
    let token = format!(
        "clone_{}",
        random
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>()
    );
    let expires_at = jiff::Timestamp::now() + TOKEN_LIFETIME;
    locked(&archivist.tokens).insert(
        token.clone(),
        CloneToken {
            resource_id: resource_id.to_owned(),
            expires_at,
        },
    );
    Ok(Response {
        response: CloneResourceWithTokenResponse {
            token,
            expires_at: instant(expires_at),
            resource: read_as(view["resource"].clone(), "a resource")?,
        },
    })
}

/// `yield:clone-resource-requested`: the token stays valid.
pub async fn clone_resource(
    archivist: &Archivist,
    command: &Object,
) -> Result<Response<GetResourceByTokenResponse>, Refusal> {
    let token = required(YieldCloneResourceRequested::NAME, command, "token")?;
    let (resource_id, expires_at) = token_of(archivist, token)?;
    let Some(view) = archivist.held_view(&resource_id)? else {
        return Err(archivist_messages_refusals_token_source_not_found().into());
    };
    Ok(Response {
        response: GetResourceByTokenResponse {
            source_resource: read_as(view["resource"].clone(), "a resource")?,
            expires_at,
        },
    })
}

/// What a copy made by `yield:clone-create` is recorded from: its command,
/// less any language.
fn clone_persisting(command: &Object) -> Object {
    let mut persist = command.clone();
    persist.remove("language");
    persist
}

/// What a `yield:clone-create` must pass before anything is recorded for it: who
/// sends it and what with, its token, and the resource the token names with its
/// view.
struct Copying<'a> {
    user: &'a str,
    instrument: Option<Vec<Instrument>>,
    token: &'a str,
    source_id: String,
    source: Object,
}

fn copying<'a>(archivist: &Archivist, command: &'a Object) -> Result<Copying<'a>, Refusal> {
    const CHANNEL: &str = YieldCloneCreate::NAME;
    let user = sender(CHANNEL, command)?;
    let instrument = instrument_of(CHANNEL, command)?;
    let token = required(CHANNEL, command, "token")?;
    let (source_id, _) = token_of(archivist, token)?;
    let Some(source) = archivist.held_view(&source_id)? else {
        return Err(archivist_messages_refusals_token_source_not_found().into());
    };
    Ok(Copying {
        user,
        instrument,
        token,
        source_id,
        source,
    })
}

/// `yield:clone-create`: spend a token on a copy, recorded as `resource_id`.
pub async fn clone_create(
    archivist: &Archivist,
    command: &Object,
    resource_id: &str,
) -> Result<YieldCloneCreated, Refusal> {
    let resource = ResourceId::new(resource_id)?;
    let Copying {
        user,
        instrument,
        token,
        source_id,
        source,
    } = copying(archivist, command)?;
    let types = read_as(
        source["resource"]["entityTypes"].clone(),
        "a resource's entityTypes",
    )?;
    let is_archived = source["resource"]["archived"] == true;
    drop(source);
    clone_persist_as(
        archivist,
        YieldCloneCreate::NAME,
        &clone_persisting(command),
        &source_id,
        types,
        resource_id,
    )
    .await?;
    let archive = command
        .get("archiveOriginal")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    if archive && !is_archived {
        archivist.append(vec![event(
            MarkArchived::NAME,
            Some(&source_id),
            user,
            instrument.as_deref(),
            Object::new(),
        )])?;
    }
    locked(&archivist.tokens).remove(token);
    Ok(YieldCloneCreated {
        response: YieldedResource {
            resource_id: resource,
        },
    })
}

/// Whether `command`, which makes a resource that is already recorded as
/// `resource_id`, is the one that recorded it: whether it would record what `made`,
/// the event that made the resource, holds, and says it was made with the same
/// instrument. Two instruments are the same whatever order their settings are
/// in, and a number is its value: `0` is `0.0`. The content's checksum is the
/// command's `contentChecksum`. A clone token is spent once its copy is made,
/// so a copy sent again is held to the parent and entity types its copy was
/// recorded with, and its token is not compared. A link that a new resource lacks is
/// recorded then. A command for a job that would make another resource than the job
/// has made is refused.
pub fn repeats(
    archivist: &Archivist,
    command: &Object,
    is_clone: bool,
    made: &Object,
    resource_id: &ResourceId,
) -> Result<bool, NotWritten> {
    let kind = if is_clone {
        YieldCloned::NAME
    } else {
        YieldCreated::NAME
    };
    if made.get("type") != Some(&json!(kind)) {
        return Ok(false);
    }
    let Some(recorded) = made.get("payload").and_then(Value::as_object) else {
        return Err(format!("the {kind} that made a resource holds no payload").into());
    };
    let checksum = required(kind, command, "contentChecksum")?;
    let is_made_with_the_same =
        || Ok::<_, Refusal>(instrument_of(kind, command)? == instrument_of(kind, made)?);
    if is_clone {
        let parent = required(kind, recorded, "parentResourceId")?;
        let Some(types) = recorded.get("entityTypes") else {
            return Err(format!("the {kind} that made a resource holds no entityTypes").into());
        };
        let would = event_payload::<YieldCloned>(&cloned(
            YieldCloneCreate::NAME,
            &clone_persisting(command),
            parent,
            read_as(types.clone(), "a recorded entityTypes")?,
            checksum,
        )?);
        return Ok(&would == recorded && is_made_with_the_same()?);
    }
    archivist.holding(|record| {
        let creating = creating(archivist, record, command)?;
        let would = event_payload::<YieldCreated>(&created(command, &creating, checksum)?);
        if &would != recorded || !is_made_with_the_same()? {
            return match creating.job {
                Some(job) => Err(Unfit::MadeAnother {
                    job_id: job.job_id,
                    resource_id: resource_id.clone(),
                }
                .into()),
                None => Ok(false),
            };
        }
        if let Some(link) = link(&creating, resource_id)?
            && !link.is_recorded(record)?
        {
            archivist.append_to(record, vec![link.event], |_| ())?;
        }
        Ok(true)
    })
}

#[cfg(test)]
mod tests {
    use super::{
        Creating, SET_BY_THE_KNOWLEDGE_BASE, clone_create, clone_token, cloned, created,
        frame_add_entity_type, frame_add_tag_schema, mark_archive, mark_commit, mark_delete,
        mark_unarchive, principal_profile, yield_clone_persist, yield_create, yield_update,
    };
    use crate::archivist::{Archivist, event_payload};
    use crate::bus;
    use crate::content::{Stored, checksum};
    use crate::jobs::testing::{over, taken};
    use serde_json::{Value, json};
    use std::os::unix::fs::symlink;
    use std::path::Path;
    use std::sync::Arc;
    use std::time::Duration;
    use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};
    use xynolog::bus::operation;
    use xynolog::channels::{
        Channel, ConversationCallTools, ConversationEndRun, ConversationReturnTool,
        ConversationStartRun, FrameAddEntityType, FrameEntityTypeAdded, FrameTagSchemaAdded,
        JobAppend, MarkAdded, MarkArchived, MarkCommit, MarkDelete, MarkUnarchived,
        MarkUpdateEntityTypes, PrincipalProfiled, YieldAddTurn, YieldCloneCreate, YieldCloned,
        YieldCreate, YieldCreated, YieldUpdate,
    };
    use xynolog::service_tables::archivist_messages;
    use xynolog::service_texts::{
        archivist_layout_event_file_name, archivist_messages_refusals_annotation_with_provenance,
        archivist_messages_refusals_storage_uri_hidden,
        archivist_messages_refusals_storage_uri_taken,
    };
    use xynolog_archivist_record::kb::Committed;
    use xynolog_archivist_record::log::Log;
    use xynolog_archivist_record::record::Record;
    use xynolog_archivist_record::traced::{self, Seen};
    use xynolog_archivist_record::{Object, ids};
    use xynolog_archivist_staging::{Bounds, staging_for};
    use xynolog_core::ids::resource_of_job;
    use xynolog_core::streams::StreamName;
    use xynolog_protocol_data::bus_registry;

    const PERSON: &str = "did:web:kb.example:users:alice%40kb.example";
    const SOFTWARE: &str = "did:web:kb.example:agents:xynolog-worker";

    fn object(value: Value) -> Object {
        let Value::Object(object) = value else {
            unreachable!("a command is an object")
        };
        object
    }

    /// What `yield:create` records, in full: an upload sent again repeats the
    /// one that was recorded only where all of it is the same.
    #[test]
    fn a_created_payload_holds_what_its_command_says_and_who_is_behind_it() {
        let command = object(json!({
            "_userId": SOFTWARE,
            "name": "Overview",
            "format": "text/markdown",
            "storageUri": "file://docs/overview.md",
            "byteSize": 12,
            "language": "en",
            "generatedFrom": { "resourceId": "res-1", "annotationId": "ann-1" },
            "generationPrompt": "Say it shorter",
        }));
        let creating = Creating {
            user: SOFTWARE,
            uri: "file://docs/overview.md",
            job: None,
            source_resource: Some("res-1"),
            source_annotation: Some("ann-1"),
            instrument: None,
            requester: SOFTWARE.to_owned(),
        };
        let payload = created(&command, &creating, "ab12").expect("created");
        let worker = json!({ "@type": "Software", "@id": SOFTWARE });
        assert_eq!(
            Value::Object(event_payload::<YieldCreated>(&payload)),
            json!({
                "name": "Overview",
                "format": "text/markdown",
                "contentChecksum": "ab12",
                "contentByteSize": 12,
                "storageUri": "file://docs/overview.md",
                "entityTypes": [],
                "language": "en",
                "isDraft": false,
                "generatedFrom": { "resourceId": "res-1", "annotationId": "ann-1" },
                "generationPrompt": "Say it shorter",
                "generator": worker,
                "creator": worker,
                "wasAttributedTo": [worker],
            })
        );
    }

    #[test]
    fn a_cloned_payload_holds_what_its_command_says_and_who_is_behind_it() {
        let command = object(json!({
            "_userId": PERSON,
            "name": "Overview (copy)",
            "format": "text/markdown",
            "storageUri": "file://docs/overview-copy.md",
            "byteSize": 12,
        }));
        let payload = cloned(
            YieldCloneCreate::NAME,
            &command,
            "res-1",
            vec!["Person".to_owned()],
            "ab12",
        )
        .expect("cloned");
        let alice = json!({ "@type": "Person", "@id": PERSON });
        assert_eq!(
            Value::Object(event_payload::<YieldCloned>(&payload)),
            json!({
                "name": "Overview (copy)",
                "format": "text/markdown",
                "contentChecksum": "ab12",
                "contentByteSize": 12,
                "storageUri": "file://docs/overview-copy.md",
                "parentResourceId": "res-1",
                "entityTypes": ["Person"],
                "generator": alice,
                "creator": alice,
                "wasAttributedTo": [alice],
            })
        );
    }

    /// Where new content came from is recorded as it was said. A copy's is
    /// not said again: its parent's record says it.
    #[test]
    fn a_created_payload_says_where_its_content_came_from_and_a_cloned_one_does_not() {
        let origin = json!({ "address": "https://example.org/overview", "learned": "given" });
        let command = object(json!({
            "_userId": PERSON,
            "name": "Overview",
            "format": "text/markdown",
            "storageUri": "file://docs/overview.md",
            "byteSize": 12,
            "originatedFrom": origin,
        }));
        let creating = Creating {
            user: PERSON,
            uri: "file://docs/overview.md",
            job: None,
            source_resource: None,
            source_annotation: None,
            instrument: None,
            requester: PERSON.to_owned(),
        };
        let payload = created(&command, &creating, "ab12").expect("created");
        assert_eq!(
            event_payload::<YieldCreated>(&payload).get("originatedFrom"),
            Some(&origin)
        );
        let copy = cloned(YieldCloneCreate::NAME, &command, "res-1", vec![], "ab12");
        assert_eq!(
            event_payload::<YieldCloned>(&copy.expect("cloned")).get("originatedFrom"),
            None
        );
    }

    /// A command that leaves out what Protocol requires of it is refused,
    /// never recorded without it.
    #[test]
    fn a_create_without_its_name_is_refused() {
        let command = object(json!({
            "_userId": PERSON,
            "format": "text/markdown",
            "storageUri": "file://docs/overview.md",
            "byteSize": 12,
        }));
        let creating = Creating {
            user: PERSON,
            uri: "file://docs/overview.md",
            job: None,
            source_resource: None,
            source_annotation: None,
            instrument: None,
            requester: PERSON.to_owned(),
        };
        let refusal = created(&command, &creating, "ab12").expect_err("refused");
        assert_eq!(refusal.message, "yield:create missing name");
    }

    /// What the knowledge base sets on an annotation, and the order one that
    /// arrives with any of it is asked for each, is what Protocol's row of that
    /// refusal says.
    #[test]
    fn what_the_knowledge_base_sets_on_an_annotation_is_what_protocol_names() {
        let refusals = archivist_messages().expect("the table reads").refusals;
        let row = refusals
            .iter()
            .find(|row| row.name == "annotation-with-provenance")
            .expect("the refusal's row");
        let (_, named) = row
            .situation
            .split_once("the first it has of ")
            .expect("the row lists the members");
        let (named, _) = named
            .split_once(", in that order")
            .expect("the row says that they are in order");
        let named: Vec<&str> = named
            .split(", ")
            .map(|member| member.trim_matches('`'))
            .collect();
        assert_eq!(named, SET_BY_THE_KNOWLEDGE_BASE);
    }

    const SHOWN: &str = "file://docs/page.md";
    const HIDDEN: &str = "file://.hidden/page.md";
    const MADE: &str = "file://docs/summary.md";

    /// The Archivist of the knowledge base under `base`, and what it publishes.
    fn started(base: &Path) -> (Archivist, UnboundedReceiver<Object>) {
        let (root, state) = (base.join("kb"), base.join("state"));
        std::fs::create_dir_all(&state).expect("the directory is made");
        let config = serde_json::from_value(json!({
            "gatewayUrl": "http://gateway.test",
            "identity": { "issuer": "http://issuer.test" },
            "root": root,
            "stateHome": state,
            "engines": { "jobs": {}, "actors": {} },
            "port": 1,
            "skipRebuild": false,
            "staging": { "flushMs": 1, "maxWaitMs": 1 },
            "logLevel": "error",
            "logFormat": "json",
        }))
        .expect("the document is an ArchivistConfig");
        let committed = Committed {
            name: "kb".to_owned(),
            domain: Some("kb.example".to_owned()),
            git_sync: false,
        };
        let bounds = Bounds {
            flush: Duration::ZERO,
            max_wait: Duration::ZERO,
        };
        let staging = staging_for(&root, false, bounds);
        let record = Record::new(&root, &state);
        let (facts, published) = unbounded_channel();
        let archivist = Archivist::new(config, root, committed, record, staging, facts, usize::MAX);
        (archivist, published)
    }

    /// One that holds a file at `SHOWN` and one at `HIDDEN`, where nothing was.
    async fn with_two_files(base: &Path) -> (Archivist, UnboundedReceiver<Object>) {
        let (archivist, published) = started(base);
        for uri in [SHOWN, HIDDEN] {
            store(&archivist, uri).await;
        }
        (archivist, published)
    }

    /// Store a file at `uri`, where nothing is.
    async fn store(archivist: &Archivist, uri: &str) {
        let bytes = b"what is there";
        let stored = archivist
            .content
            .store_new(uri, bytes, &checksum(bytes))
            .await;
        assert_eq!(stored, Ok(Stored::New));
    }

    /// A command of `PERSON`'s that names the file at `uri`, with the members `more` holds.
    fn naming(uri: &str, more: Value) -> Object {
        let mut command = object(json!({ "_userId": PERSON, "storageUri": uri }));
        command.extend(object(more));
        command
    }

    /// An annotation of `resource`, as a writer sends one.
    fn annotation(id: &str, resource: &str) -> Value {
        json!({
            "@context": "http://www.w3.org/ns/anno.jsonld",
            "type": "Annotation",
            "id": id,
            "motivation": "highlighting",
            "target": { "source": resource },
            "created": "2026-01-01T00:00:00.000Z",
        })
    }

    /// An annotation that arrives with a member the knowledge base sets is
    /// refused by the first it has, and nothing of it is recorded.
    #[tokio::test(flavor = "multi_thread")]
    async fn an_annotation_that_says_who_or_what_made_it_is_refused() {
        let base = std::env::temp_dir().join(format!("archivist-commands-{}", ids::mint()));
        let (archivist, published) = with_two_files(&base).await;
        for (at, first) in SET_BY_THE_KNOWLEDGE_BASE.into_iter().enumerate() {
            let mut sent = annotation("ann-1", "res-1");
            for member in SET_BY_THE_KNOWLEDGE_BASE[at..].iter().rev() {
                sent[*member] = json!("whoever");
            }
            let command = object(json!({
                "_userId": PERSON,
                "resourceId": "res-1",
                "annotations": [sent],
            }));
            let refusal = mark_commit(&archivist, &command).await;
            assert_eq!(
                refusal.expect_err("a refusal").message,
                archivist_messages_refusals_annotation_with_provenance(
                    MarkCommit::NAME,
                    first,
                    "ann-1"
                )
            );
        }
        assert!(published.is_empty(), "something was recorded");
        std::fs::remove_dir_all(base).expect("the directory is removed");
    }

    /// The facts queued to be published since they were last taken.
    fn facts(published: &mut UnboundedReceiver<Object>) -> Vec<Value> {
        std::iter::from_fn(|| published.try_recv().ok())
            .map(|fact| json!([fact["type"], fact.get("resourceId"), fact["payload"]]))
            .collect()
    }

    /// Of the same type sent twice, the second is answered that it changed
    /// nothing, and queues no fact. So is the same schema, and another under
    /// its id is a change.
    #[tokio::test(flavor = "multi_thread")]
    async fn an_addition_the_vocabulary_holds_changes_nothing_and_is_not_published() {
        let base = std::env::temp_dir().join(format!("archivist-commands-{}", ids::mint()));
        let (archivist, mut published) = with_two_files(&base).await;
        let tag = |tag: &str| object(json!({ "_userId": PERSON, "tag": tag }));
        for (sent, changed) in [("Person", true), ("Person", false), ("person", true)] {
            let answer = frame_add_entity_type(&archivist, &tag(sent)).await;
            assert_eq!(answer.expect("it is answered").response.changed, changed);
        }
        let schema = |name: &str| json!({ "id": "one", "name": name });
        for (name, changed) in [("A", true), ("A", false), ("B", true), ("A", true)] {
            let command = object(json!({ "_userId": SOFTWARE, "schema": schema(name) }));
            let answer = frame_add_tag_schema(&archivist, &command).await;
            assert_eq!(answer.expect("it is answered").response.changed, changed);
        }
        let added = |tag: &str| json!([FrameEntityTypeAdded::NAME, null, { "entityType": tag }]);
        let schema_added =
            |name: &str| json!([FrameTagSchemaAdded::NAME, null, { "schema": schema(name) }]);
        assert_eq!(
            facts(&mut published),
            [
                added("Person"),
                added("person"),
                schema_added("A"),
                schema_added("B"),
                schema_added("A"),
            ]
        );
        std::fs::remove_dir_all(base).expect("the directory is removed");
    }

    /// Only a person or an agent has a name recorded, and only when it is not
    /// the one they have.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_name_is_recorded_when_it_is_new_and_a_principals() {
        let base = std::env::temp_dir().join(format!("archivist-commands-{}", ids::mint()));
        let (archivist, mut published) = with_two_files(&base).await;
        let called = |who: &str, name: &str| object(json!({ "_userId": who, "name": name }));
        for (who, name) in [
            (PERSON, "Alice"),
            (PERSON, "Alice"),
            (SOFTWARE, "Alice"),
            (PERSON, "Alice A."),
            (PERSON, "Alice"),
        ] {
            let recorded = principal_profile(&archivist, &called(who, name)).await;
            assert!(recorded.is_ok(), "{who} is a principal");
        }
        for nobody in ["did:web:kb.example", "alice"] {
            let recorded = principal_profile(&archivist, &called(nobody, "Alice")).await;
            assert!(recorded.is_err(), "{nobody} is no principal");
        }
        let named = |name: &str| json!([PrincipalProfiled::NAME, null, { "name": name }]);
        assert_eq!(
            facts(&mut published),
            [
                named("Alice"),
                named("Alice"),
                named("Alice A."),
                named("Alice")
            ]
        );
        std::fs::remove_dir_all(base).expect("the directory is removed");
    }

    /// What a worker makes for a person is the person's, made by the worker. So
    /// is what the job then writes on the resource it made: that resource's
    /// record says who it was for. A `generator` that a command holds is no
    /// member of it.
    #[tokio::test(flavor = "multi_thread")]
    async fn what_a_job_makes_is_attributed_to_who_asked_for_it_and_who_did_it() {
        let base = std::env::temp_dir().join(format!("archivist-commands-{}", ids::mint()));
        let (archivist, mut published) = with_two_files(&base).await;
        let alice = json!({ "@type": "Person", "@id": PERSON });
        let worker = json!({ "@type": "Software", "@id": SOFTWARE });
        let behind =
            |made: &Value| json!([made["creator"], made["generator"], made["wasAttributedTo"]]);
        let by_alice = json!([alice, alice, [alice]]);
        let by_the_worker_for_alice = json!([alice, worker, [alice, worker]]);

        let source = ids::mint();
        let new = json!({ "name": "Page", "format": "text/markdown" });
        let created = yield_create(&archivist, &naming(SHOWN, new), &source).await;
        assert!(created.is_ok(), "{created:?}");
        let event = published.try_recv().expect("the source's creation");
        assert_eq!(behind(&event["payload"]), by_alice);

        let does = json!({ "jobType": "yield", "yields": "resource" });
        let attempt = taken(&archivist, &source, "job-1", SOFTWARE, does).await;
        published.try_recv().expect("the job's assignment");

        store(&archivist, MADE).await;
        let made = resource_of_job(&"job-1".parse().expect("an id"));
        let command = json!({
            "_userId": SOFTWARE,
            "storageUri": MADE,
            "name": "Summary",
            "format": "text/markdown",
            "jobId": "job-1",
            "attempt": attempt,
            "generatedFrom": { "resourceId": source },
            "generator": { "@type": "Software", "@id": "did:web:kb.example:agents:another" },
        });
        let created = yield_create(&archivist, &object(command), &made).await;
        assert!(created.is_ok(), "{created:?}");
        let event = published.try_recv().expect("the made resource's creation");
        assert_eq!(behind(&event["payload"]), by_the_worker_for_alice);
        let link = published.try_recv().expect("the link to it");
        assert_eq!(link["resourceId"], json!(source));
        assert_eq!(
            behind(&link["payload"]["annotation"]),
            by_the_worker_for_alice
        );

        let command = json!({
            "_userId": SOFTWARE,
            "resourceId": made,
            "jobId": "job-1",
            "attempt": attempt,
            "annotations": [annotation("ann-1", &made)],
        });
        let written = mark_commit(&archivist, &object(command)).await;
        assert!(written.is_ok(), "{written:?}");
        let event = published.try_recv().expect("the annotation");
        assert_eq!(
            behind(&event["payload"]["annotation"]),
            by_the_worker_for_alice
        );
        std::fs::remove_dir_all(base).expect("the directory is removed");
    }

    /// `SOFTWARE` takes `job_id`, a mark job that `PERSON` asked for, on
    /// `resource_id`: the attempt.
    async fn marking(archivist: &Archivist, resource_id: &str, job_id: &str) -> u64 {
        let does = json!({ "jobType": "mark" });
        taken(archivist, resource_id, job_id, SOFTWARE, does).await
    }

    /// A holder who hears nothing of a batch sends it again, and whoever takes
    /// the job after them may make the same annotations. Neither brings back what
    /// somebody deleted meanwhile. A job taken later does.
    #[tokio::test(flavor = "multi_thread")]
    async fn what_is_deleted_while_a_job_runs_stays_deleted() {
        let base = std::env::temp_dir().join(format!("archivist-commands-{}", ids::mint()));
        let (archivist, mut published) = with_two_files(&base).await;
        let source = ids::mint();
        let new = json!({ "name": "Page", "format": "text/markdown" });
        let created = yield_create(&archivist, &naming(SHOWN, new), &source).await;
        assert!(created.is_ok(), "{created:?}");

        let commit = async |on: &str, job: Option<(&str, u64)>| {
            let mut command = object(json!({
                "_userId": SOFTWARE,
                "resourceId": on,
                "annotations": [annotation("ann-1", on), annotation("ann-2", on)],
            }));
            if let Some((job_id, attempt)) = job {
                command.extend(object(json!({ "jobId": job_id, "attempt": attempt })));
            }
            let written = mark_commit(&archivist, &command).await;
            assert_eq!(written.expect("it is answered").response.persisted, 2);
        };
        let delete = async |on: &str| {
            let deleting = json!({ "_userId": PERSON, "resourceId": on, "annotationId": "ann-1" });
            let deleted = mark_delete(&archivist, &object(deleting)).await;
            assert!(deleted.is_ok(), "{deleted:?}");
        };
        let mut added = || {
            let mut added = Vec::new();
            while let Ok(event) = published.try_recv() {
                if event["type"] == MarkAdded::NAME {
                    added.push(event["payload"]["annotation"]["id"].clone());
                }
            }
            added
        };

        let none = Vec::<Value>::new();
        let first = marking(&archivist, &source, "job-1").await;
        commit(&source, Some(("job-1", first))).await;
        assert_eq!(added(), ["ann-1", "ann-2"]);
        delete(&source).await;
        commit(&source, Some(("job-1", first))).await;
        assert_eq!(added(), none, "the batch sent again");
        over(&archivist, &source, "job-1", "job:failed").await;
        let second = marking(&archivist, &source, "job-1").await;
        commit(&source, Some(("job-1", second))).await;
        assert_eq!(added(), none, "the next attempt");
        let later = marking(&archivist, &source, "job-2").await;
        commit(&source, Some(("job-2", later))).await;
        assert_eq!(added(), ["ann-1"], "a later job");
        delete(&source).await;
        commit(&source, None).await;
        assert_eq!(added(), ["ann-1"], "a commit for no job");

        // On what the job made, whose log says nothing of when it was taken.
        let does = json!({ "jobType": "yield", "yields": "resource" });
        let attempt = taken(&archivist, &source, "job-3", SOFTWARE, does).await;
        store(&archivist, MADE).await;
        let made = resource_of_job(&"job-3".parse().expect("an id"));
        let command = json!({
            "_userId": SOFTWARE,
            "storageUri": MADE,
            "name": "Summary",
            "format": "text/markdown",
            "jobId": "job-3",
            "attempt": attempt,
            "generatedFrom": { "resourceId": source },
        });
        let created = yield_create(&archivist, &object(command), &made).await;
        assert!(created.is_ok(), "{created:?}");
        assert_eq!(
            added().len(),
            1,
            "the link to it from what it was made from"
        );
        commit(&made, Some(("job-3", attempt))).await;
        assert_eq!(added(), ["ann-1", "ann-2"]);
        delete(&made).await;
        commit(&made, Some(("job-3", attempt))).await;
        assert_eq!(added(), none, "on what the job made");
        std::fs::remove_dir_all(base).expect("the directory is removed");
    }

    /// The file is put back with part of a line after its last, as a write that
    /// failed leaves it.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_batch_after_one_whose_log_could_not_be_read_is_on_a_line_of_its_own() {
        let base = std::env::temp_dir().join(format!("archivist-commands-{}", ids::mint()));
        let (archivist, _published) = with_two_files(&base).await;
        let source = ids::mint();
        let new = json!({ "name": "Page", "format": "text/markdown" });
        let created = yield_create(&archivist, &naming(SHOWN, new), &source).await;
        assert!(created.is_ok(), "{created:?}");
        let attempt = marking(&archivist, &source, "job-1").await;
        let batch = object(json!({
            "_userId": SOFTWARE,
            "resourceId": source,
            "jobId": "job-1",
            "attempt": attempt,
            "annotations": [annotation("ann-1", &source)],
        }));

        let stream = StreamName::Resource(source.parse().expect("an id"));
        let dir = archivist.record().log.stream_dir(&stream);
        let file = dir.join(archivist_layout_event_file_name(1));
        let whole = std::fs::read_to_string(&file).expect("its file is read");
        std::fs::remove_file(&file).expect("its file is taken away");
        std::fs::create_dir(&file).expect("a directory is in its place");
        assert!(mark_commit(&archivist, &batch).await.is_err());
        std::fs::remove_dir(&file).expect("the directory is taken away");
        let cut = &whole[..whole.len() / 2];
        std::fs::write(&file, format!("{whole}{cut}")).expect("its file is put back");

        done(&archivist, MarkCommit::NAME, &batch).await;
        let held = std::fs::read_to_string(&file).expect("its file is read");
        let lines: Vec<&str> = held.lines().collect();
        assert_eq!((lines.len(), lines[2]), (4, cut));
        let events = archivist.events(&source, |events| Ok(events.count()));
        assert_eq!(events.expect("its events are read"), 3);
        std::fs::remove_dir_all(base).expect("the directory is removed");
    }

    /// The view is put back without the annotation, as a write of it that failed
    /// leaves it.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_batch_sent_again_is_in_the_view_that_did_not_take_it_in() {
        let base = std::env::temp_dir().join(format!("archivist-commands-{}", ids::mint()));
        let (archivist, mut published) = with_two_files(&base).await;
        let source = ids::mint();
        let new = json!({ "name": "Page", "format": "text/markdown" });
        let created = yield_create(&archivist, &naming(SHOWN, new), &source).await;
        assert!(created.is_ok(), "{created:?}");
        let attempt = marking(&archivist, &source, "job-1").await;

        for (id, sent_by) in [
            (
                "ann-1",
                json!({ "_userId": SOFTWARE, "jobId": "job-1", "attempt": attempt }),
            ),
            ("ann-2", json!({ "_userId": PERSON })),
        ] {
            let mut batch =
                object(json!({ "resourceId": source, "annotations": [annotation(id, &source)] }));
            batch.extend(object(sent_by));
            let path = archivist.record().views.path(&source).expect("a path");
            let before = std::fs::read(&path).expect("its view is read");
            done(&archivist, MarkCommit::NAME, &batch).await;
            std::fs::write(&path, before).expect("its view is put back");
            while published.try_recv().is_ok() {}

            done(&archivist, MarkCommit::NAME, &batch).await;
            let view = archivist.held_view(&source).expect("a view is read");
            let view = view.expect("the resource has a view");
            let held = view["annotations"]["annotations"].as_array();
            let last = held.and_then(|held| held.last()).expect("one is held");
            assert_eq!(last["id"], json!(id));
            let fact = published.try_recv().expect("it is published");
            assert_eq!(fact["payload"]["annotation"]["id"], json!(id));
        }
        std::fs::remove_dir_all(base).expect("the directory is removed");
    }

    /// A deletion comes on a channel of its own, so it is recorded at any moment
    /// of a commit's.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn what_is_deleted_as_its_batch_is_sent_again_stays_deleted() {
        let base = std::env::temp_dir().join(format!("archivist-commands-{}", ids::mint()));
        let (archivist, _published) = with_two_files(&base).await;
        let archivist = Arc::new(archivist);
        let source = ids::mint();
        let new = json!({ "name": "Page", "format": "text/markdown" });
        let created = yield_create(&archivist, &naming(SHOWN, new), &source).await;
        assert!(created.is_ok(), "{created:?}");
        let attempt = marking(&archivist, &source, "job-1").await;

        for at in 0..20 {
            let id = format!("ann-{at}");
            let batch = object(json!({
                "_userId": SOFTWARE,
                "resourceId": source,
                "jobId": "job-1",
                "attempt": attempt,
                "annotations": [annotation(&id, &source)],
            }));
            let deletion =
                object(json!({ "_userId": PERSON, "resourceId": source, "annotationId": id }));
            done(&archivist, MarkCommit::NAME, &batch).await;
            let sent = [(MarkCommit::NAME, batch), (MarkDelete::NAME, deletion)];
            let at_once = sent.map(|(channel, command)| {
                let archivist = archivist.clone();
                tokio::spawn(async move { done(&archivist, channel, &command).await })
            });
            for answered in at_once {
                answered.await.expect("it is answered");
            }
        }
        let view = archivist.held_view(&source).expect("a view is read");
        let view = view.expect("the resource has a view");
        assert_eq!(view["annotations"]["annotations"], json!([]));
        std::fs::remove_dir_all(base).expect("the directory is removed");
    }

    /// Send `command` of `PERSON`'s on `channel`, and hold that it is not
    /// refused: a channel that is an operation's request is answered with its
    /// result, and any other with nothing.
    async fn done(archivist: &Archivist, channel: &str, command: &Object) {
        let (replied, payload) = bus::handle(archivist, channel, command)
            .await
            .map(|reply| (reply.channel, reply.payload))
            .unzip();
        assert_eq!(
            replied,
            operation(channel).map(|operation| operation.result),
            "{channel}: {payload:?}"
        );
    }

    /// Each command whose channel Protocol says takes an instrument records it
    /// on every event it appends, and never in a payload. Each other records
    /// none, though it is sent one.
    #[tokio::test(flavor = "multi_thread")]
    async fn what_a_command_was_done_with_is_on_every_event_it_appends() {
        let protocol = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../protocol");
        let registry = bus_registry(&protocol).expect("bus/registry.json is read as its type");
        let (field, takes) = (&registry.instrument.field, &registry.instrument.takes);
        // What is said of a job is the dispatcher's, which passes on what it was done with in the event it has appended.
        for channel in takes.iter().filter(|channel| !channel.starts_with("job:")) {
            assert!(
                bus::COMMANDS.contains(&channel.as_str()),
                "{channel} takes an instrument, and is no command of the Archivist's"
            );
        }

        for channel in bus::COMMANDS {
            let base = std::env::temp_dir().join(format!("archivist-commands-{}", ids::mint()));
            let (archivist, mut published) = with_two_files(&base).await;
            let id = ids::mint();
            let new = json!({ "name": "Page", "format": "text/markdown" });
            let created = yield_create(&archivist, &naming(SHOWN, new), &id).await;
            assert!(created.is_ok(), "{created:?}");
            let token = clone_token(&archivist, &object(json!({ "resourceId": id }))).await;
            let token = token.expect("a token").response.token;
            store(&archivist, MADE).await;
            let place = match channel {
                // Its resource's own.
                YieldUpdate::NAME => SHOWN,
                _ => MADE,
            };

            // What a command on any channel may hold, all of it at once. Two of
            // the lists are there for a command that appends an event for each.
            let instrument = json!([{ "name": "A pencil", "settings": { "hardness": 2 } }]);
            let mut command = object(json!({
                "_userId": PERSON,
                "resourceId": id,
                "parentResourceId": id,
                "token": token,
                "archiveOriginal": true,
                "storageUri": place,
                "name": "Page",
                "format": "text/markdown",
                "generatedFrom": { "resourceId": id, "annotationId": "ann-1" },
                "request": { "motivation": "highlighting", "target": { "source": id } },
                "annotations": [annotation("ann-1", &id), annotation("ann-2", &id)],
                "annotationId": "ann-1",
                "operations": [{
                    "op": "add",
                    "item": { "type": "TextualBody", "value": "A note" },
                }],
                "currentEntityTypes": ["Person"],
                "updatedEntityTypes": ["Place", "Event"],
                "tag": "Date",
                "schema": {
                    "id": "irac",
                    "name": "IRAC",
                    "description": "The parts of a case",
                    "domain": "legal",
                    "tags": [],
                },
                "after": 0,
                "event": {
                    "type": "job:cancelled",
                    "payload": {
                        "jobId": "job-1",
                        "jobType": "mark",
                        "requester": PERSON,
                        "cancelRequestedBy": PERSON,
                    },
                },
                "conversationId": "c",
                "turnId": "q",
                "runId": "r",
                "answersTurnId": "q",
                "shownFromTurnId": "q",
                "givenResourceIds": [],
                "calls": [{ "callId": "k", "tool": "browse", "arguments": {} }],
                "callId": "k",
                "told": "One.",
            }));
            // A conversation with a turn, and a run that answers it and has called a tool.
            let mut begins = command.clone();
            begins.remove("runId");
            done(&archivist, YieldAddTurn::NAME, &begins).await;
            for has in [ConversationStartRun::NAME, ConversationCallTools::NAME] {
                done(&archivist, has, &command).await;
            }
            // What each says that is not what was said already, or not what another command says by the same member.
            let its_own = match channel {
                YieldAddTurn::NAME => json!({ "turnId": "a", "priorTurnId": "q" }),
                ConversationStartRun::NAME => json!({ "runId": "another" }),
                ConversationCallTools::NAME => {
                    json!({ "calls": [{ "callId": "another", "tool": "browse", "arguments": {} }] })
                }
                ConversationReturnTool::NAME => json!({ "outcome": "returned" }),
                ConversationEndRun::NAME => json!({ "outcome": "stopped" }),
                JobAppend::NAME => json!({ "jobId": "job-1" }),
                _ => json!({}),
            };
            command.extend(object(its_own));
            for entity_type in ["Place", "Event"] {
                let known = json!({ "_userId": PERSON, "tag": entity_type });
                done(&archivist, FrameAddEntityType::NAME, &object(known)).await;
            }
            while published.try_recv().is_ok() {}

            command.insert(field.clone(), instrument.clone());
            done(&archivist, channel, &command).await;
            let mut appended = Vec::new();
            while let Ok(event) = published.try_recv() {
                appended.push(event);
            }
            let expected = match channel {
                // Its link from the annotation it was generated for.
                YieldCreate::NAME => 2,
                // Its original's archive.
                YieldCloneCreate::NAME => 2,
                MarkCommit::NAME => 2,
                // Two added, and one removed.
                MarkUpdateEntityTypes::NAME => 3,
                _ => 1,
            };
            assert_eq!(appended.len(), expected, "{channel}: {appended:?}");
            let said = takes
                .iter()
                .any(|taking| taking == channel)
                .then_some(&instrument);
            for event in &appended {
                assert_eq!(event.get(field), said, "{channel}: {event:?}");
                let payload = event["payload"].to_string();
                assert!(!payload.contains("A pencil"), "{channel}: {payload}");
            }
            std::fs::remove_dir_all(base).expect("the directory is removed");
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_command_that_names_a_hidden_place_is_refused_and_changes_nothing() {
        let base = std::env::temp_dir().join(format!("archivist-commands-{}", ids::mint()));
        let (archivist, mut published) = with_two_files(&base).await;

        let new = json!({ "name": "Page", "format": "text/markdown" });
        let id = ids::mint();
        let shown = yield_create(&archivist, &naming(SHOWN, new.clone()), &id).await;
        assert!(shown.is_ok(), "{shown:?}");
        published.try_recv().expect("the resource's creation");
        let of_it = json!({ "resourceId": id });
        let token = clone_token(&archivist, &object(of_it.clone())).await;
        let token = token.expect("a token").response.token;

        let mut copy = new.clone();
        copy["parentResourceId"] = json!(id);
        let mut by_token = new.clone();
        by_token["token"] = json!(token);
        let hidden = |more: &Value| naming(HIDDEN, more.clone());
        let done = [
            yield_create(&archivist, &hidden(&new), &ids::mint())
                .await
                .map(drop)
                .map_err(|why| why.of_a_command(YieldCreate::NAME)),
            yield_clone_persist(&archivist, &hidden(&copy))
                .await
                .map(drop),
            clone_create(&archivist, &hidden(&by_token), &ids::mint())
                .await
                .map(drop),
            yield_update(&archivist, &hidden(&of_it)).await.map(drop),
        ];
        for answer in done {
            assert_eq!(
                answer.expect_err("a refusal").message,
                archivist_messages_refusals_storage_uri_hidden(HIDDEN)
            );
        }
        assert!(published.is_empty(), "something was recorded");
        assert_eq!(archivist.content.exists(HIDDEN).await, Ok(true));
        std::fs::remove_dir_all(base).expect("the directory is removed");
    }

    /// The place of a resource's file is that resource's, by whatever name, and
    /// though the file is the one the command says it is.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_new_resource_at_the_place_of_another_is_refused_and_changes_nothing() {
        const AGAIN: &str = "file://docs/./page.md";
        const LINKED: &str = "file://linked/page.md";
        let base = std::env::temp_dir().join(format!("archivist-commands-{}", ids::mint()));
        let (archivist, mut published) = with_two_files(&base).await;
        symlink("docs", base.join("kb/linked")).expect("the link is made");
        let new = json!({ "name": "Page", "format": "text/markdown" });
        let id = ids::mint();
        let first = yield_create(&archivist, &naming(SHOWN, new.clone()), &id).await;
        assert!(first.is_ok(), "{first:?}");
        published.try_recv().expect("the resource's creation");
        let token = clone_token(&archivist, &object(json!({ "resourceId": id }))).await;
        let token = token.expect("a token").response.token;

        let mut copy = new.clone();
        copy["parentResourceId"] = json!(id);
        let mut by_token = new.clone();
        by_token["token"] = json!(token);
        for uri in [SHOWN, AGAIN, LINKED] {
            let there = |more: &Value| naming(uri, more.clone());
            let done = [
                yield_create(&archivist, &there(&new), &ids::mint())
                    .await
                    .map(drop)
                    .map_err(|why| why.of_a_command(YieldCreate::NAME)),
                yield_clone_persist(&archivist, &there(&copy))
                    .await
                    .map(drop),
                clone_create(&archivist, &there(&by_token), &ids::mint())
                    .await
                    .map(drop),
            ];
            for answer in done {
                assert_eq!(
                    answer.expect_err("a refusal").message,
                    archivist_messages_refusals_storage_uri_taken(uri)
                );
            }
        }
        assert!(published.is_empty(), "something was recorded");
        std::fs::remove_dir_all(base).expect("the directory is removed");
    }

    /// Protocol's two commands hold no `storageUri`, and the gateway sends on a member that a
    /// command's schema does not name.
    #[tokio::test(flavor = "multi_thread")]
    async fn an_archive_and_an_unarchive_that_name_a_file_leave_it_and_are_recorded() {
        let base = std::env::temp_dir().join(format!("archivist-commands-{}", ids::mint()));
        let (archivist, mut published) = with_two_files(&base).await;
        let id = ids::mint();
        let new = json!({ "name": "Page", "format": "text/markdown" });
        let created = yield_create(&archivist, &naming(SHOWN, new), &id).await;
        assert!(created.is_ok(), "{created:?}");
        published.try_recv().expect("the resource's creation");

        for uri in [SHOWN, HIDDEN] {
            let command = naming(uri, json!({ "resourceId": id }));
            let archived = mark_archive(&archivist, &command).await;
            assert!(archived.is_ok(), "{uri}: {archived:?}");
            let event = published.try_recv().expect("the archive");
            assert_eq!(event["type"], MarkArchived::NAME, "{uri}");
            assert_eq!(archivist.content.exists(uri).await, Ok(true), "{uri}");

            let unarchived = mark_unarchive(&archivist, &command).await;
            assert!(unarchived.is_ok(), "{uri}: {unarchived:?}");
            let event = published.try_recv().expect("the unarchive");
            assert_eq!(event["type"], MarkUnarchived::NAME, "{uri}");
        }
        std::fs::remove_dir_all(base).expect("the directory is removed");
    }

    /// The annotations before the one a batch is refused for are recorded, each
    /// once.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_batch_records_the_annotations_before_the_one_it_refuses() {
        let base = std::env::temp_dir().join(format!("archivist-commands-{}", ids::mint()));
        let (archivist, mut published) = with_two_files(&base).await;
        let id = ids::mint();
        let new = json!({ "name": "Page", "format": "text/markdown" });
        let created = yield_create(&archivist, &naming(SHOWN, new), &id).await;
        assert!(created.is_ok(), "{created:?}");
        published.try_recv().expect("the resource's creation");

        let mut by_another = annotation("third", &id);
        by_another["creator"] = json!({ "type": "Person", "name": "Somebody" });
        let sent = [
            annotation("first", &id),
            annotation("second", &id),
            annotation("first", &id),
            by_another,
            annotation("fourth", &id),
        ];
        let command = object(json!({ "_userId": PERSON, "resourceId": id, "annotations": sent }));
        let refusal = mark_commit(&archivist, &command)
            .await
            .expect_err("a refusal");
        assert_eq!(
            refusal.message,
            archivist_messages_refusals_annotation_with_provenance(
                MarkCommit::NAME,
                "creator",
                "third"
            )
        );
        for expected in ["first", "second"] {
            let fact = published.try_recv().expect("an annotation's fact");
            assert_eq!(fact["annotation"]["id"], expected);
            assert_eq!(fact["annotation"], fact["payload"]["annotation"]);
        }
        assert!(published.is_empty(), "more was recorded");
        std::fs::remove_dir_all(base).expect("the directory is removed");
    }

    fn res_1() -> StreamName {
        "resources/res-1".parse().expect("a stream's name")
    }

    /// A file is on the disk before the event that names it, and that event
    /// before any view has it and before it is published. A batch is written
    /// once and flushed once.
    #[tokio::test(flavor = "multi_thread")]
    async fn what_is_recorded_is_on_the_disk_before_it_is_viewed_or_published() {
        let test =
            "commands::tests::what_is_recorded_is_on_the_disk_before_it_is_viewed_or_published";
        let base = std::env::temp_dir().join(format!("archivist-commands-{}", ids::mint()));
        std::fs::create_dir_all(&base).expect("the directory is made");
        let Some(seen) = traced::seen(test, &base) else {
            let (archivist, mut published) = with_two_files(&std::env::temp_dir()).await;
            traced::say("stored");
            let new = json!({ "name": "Page", "format": "text/markdown" });
            let created = yield_create(&archivist, &naming(SHOWN, new), "res-1").await;
            assert!(created.is_ok(), "{created:?}");
            published.try_recv().expect("the resource's creation");
            traced::say("created");
            let sent = [
                annotation("first", "res-1"),
                annotation("second", "res-1"),
                annotation("third", "res-1"),
            ];
            let command = json!({ "_userId": PERSON, "resourceId": "res-1", "annotations": sent });
            let committed = mark_commit(&archivist, &object(command)).await;
            assert!(committed.is_ok(), "{committed:?}");
            traced::say("committed");
            return;
        };
        std::fs::remove_dir_all(&base).expect("the directory is removed");

        let dir = Log::new(Path::new("/kb")).stream_dir(&res_1());
        let name = |path: &Path| traced::call("fsync", path.to_str().expect("a path of letters"));
        let events = dir.join(archivist_layout_event_file_name(1));
        let events = events.to_str().expect("a path of letters");
        let recorded = [
            traced::call("write", events),
            traced::call("fdatasync", events),
        ];
        let between = |from: &str, to: &str| {
            let at = |what: &str| {
                let said = Seen::Said(what.to_owned());
                seen.iter()
                    .position(|seen| *seen == said)
                    .expect("it was said")
            };
            seen[at(from) + 1..at(to)].to_vec()
        };

        let mut creating = vec![
            traced::call("fdatasync", "/kb/docs/page.md"),
            traced::call("fsync", "/kb/docs"),
            traced::call("fsync", "/kb"),
        ];
        creating.extend(
            dir.ancestors()
                .take_while(|path| *path != Path::new("/"))
                .map(name),
        );
        creating.extend(recorded.clone());
        for (done, expected) in [
            (between("stored", "created"), creating),
            (between("created", "committed"), recorded.to_vec()),
        ] {
            let (on_the_disk, viewed) = done.split_at(expected.len());
            assert_eq!(on_the_disk, expected);
            assert!(!viewed.is_empty(), "its view is written after");
            for seen in viewed {
                let of_the_state =
                    matches!(seen, Seen::Call(_, path) if path.starts_with("/state/"));
                assert!(of_the_state, "{seen:?}");
            }
        }
    }

    /// The log's flush fails, and no other.
    #[tokio::test(flavor = "multi_thread")]
    async fn an_event_that_cannot_be_flushed_ends_the_process_and_is_recorded_when_sent_again() {
        let test = "commands::tests::an_event_that_cannot_be_flushed_ends_the_process_and_is_recorded_when_sent_again";
        let base = std::env::temp_dir().join(format!("archivist-commands-{}", ids::mint()));
        std::fs::create_dir_all(&base).expect("the directory is made");
        let new = naming(SHOWN, json!({ "name": "Page", "format": "text/markdown" }));
        let log = Log::new(&base.join("kb"));
        let dir = log.stream_dir(&res_1());
        let events = dir.join(archivist_layout_event_file_name(1));
        let failing = [
            "strace",
            "-f",
            "-qq",
            "-o",
            "/dev/null",
            "-P",
            events.to_str().expect("a path of letters"),
            "-e",
            "inject=fdatasync:error=EIO",
        ];
        let Some(ended) = traced::again(test, &failing, &base) else {
            let (archivist, _published) = with_two_files(&std::env::temp_dir()).await;
            let answer = yield_create(&archivist, &new, "res-1").await;
            panic!("it was answered: {answer:?}");
        };
        let read = || -> Vec<Object> {
            let events = log.events(&res_1()).expect("the stream is found");
            events.collect::<Result<_, _>>().expect("it is read")
        };
        let left = read();
        let (archivist, mut published) = started(&base);
        let again = yield_create(&archivist, &new, "res-1").await;
        let held = read();
        std::fs::remove_dir_all(&base).expect("the directory is removed");

        let printed = [ended.stdout, ended.stderr].concat();
        let printed = String::from_utf8_lossy(&printed);
        assert_eq!(ended.status.code(), Some(1), "{printed}");
        assert_eq!(left, Vec::<Object>::new());
        assert!(again.is_ok(), "{again:?}");
        assert_eq!(held.len(), 1);
        assert_eq!(
            published.try_recv().expect("its fact")["type"],
            YieldCreated::NAME
        );
    }
}
