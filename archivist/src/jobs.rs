//! A job by the log of its resource (ARCHIVIST.md § A job): what the log tells of
//! it, the event the dispatcher has appended there, and what the job's holder may
//! write for it (§ Attribution).

use crate::archivist::{Archivist, Refusal, read_as, recorded};
use crate::commands::sender;
use serde_json::{Value, json};
use std::collections::HashSet;
use xynolog::channels::{
    Channel, JobAppend, JobAssigned, JobCancelAccepted, JobCancelled, JobCompleted, JobFailed,
    JobReleased, MarkAdded, MarkRemoved, YieldCreated, YieldRepresentationAdded,
};
use xynolog::service_texts::{
    archivist_messages_http_representation_text_attempt_not_open,
    archivist_messages_http_representation_text_half_cited,
    archivist_messages_http_representation_text_not_the_holder,
    archivist_messages_http_representation_text_of_another_job,
    archivist_messages_http_representation_text_unassigned,
    archivist_messages_refusals_attempt_not_open, archivist_messages_refusals_job_half_cited,
    archivist_messages_refusals_job_made_another, archivist_messages_refusals_job_not_for_this,
    archivist_messages_refusals_not_the_holder, archivist_messages_refusals_sourceless_create,
    archivist_messages_refusals_unassigned_job,
};
use xynolog::types::{
    AnchoredTextMade, AnnotationsMade, JobAppendCommand, JobAppendEvent, JobAppendOk,
    JobAppendOkResponse, JobAssignedPayload, JobAttempt, JobCancelledPayload, JobCompletedPayload,
    JobFailedPayload, JobId, JobMade, JobType, JobYield, ResourceId, ResourceMade, UserId,
};
use xynolog_archivist_record::record::Record;
use xynolog_archivist_record::{Object, RecordError};
use xynolog_core::ids::resource_of_job;

/// The events that end an attempt.
const ENDS: [&str; 4] = [
    JobReleased::NAME,
    JobCompleted::NAME,
    JobFailed::NAME,
    JobCancelled::NAME,
];

/// Whether `kind` is one of the events by which a log tells of a job.
fn tells_of_a_job(kind: &str) -> bool {
    [JobAssigned::NAME, JobCancelAccepted::NAME].contains(&kind) || ENDS.contains(&kind)
}

/// What the log of a resource tells of a job, and of the annotations that the
/// resource holds.
pub struct Told {
    job_id: JobId,
    /// How many of the job's events it has.
    count: u64,
    /// Those of the job's last attempt, from its `job:assigned` on, or the
    /// `job:cancelled` of a job that nobody has taken.
    last: Vec<Object>,
    /// The resource that this one was made from, where the job made it.
    made_from: Option<String>,
    /// The annotations that were added for the job.
    added: HashSet<String>,
    held: HashSet<String>,
    /// The annotations that somebody removed while the job ran: since it was first
    /// taken, or at any time on a resource it made.
    pub removed: HashSet<String>,
    /// The checksum of the last anchored text that was added for the job.
    text: Option<String>,
    is_begun: bool,
}

/// The last time that somebody took a job.
struct Taken {
    holder: UserId,
    /// What the job was given with, unless that attempt is over.
    open: Option<JobAssignedPayload>,
}

fn is_text(added: &Value) -> bool {
    added["representation"]["rel"] == json!(xynolog::types::RepresentationRel::AnchoredText)
}

impl Told {
    pub fn of(job_id: &JobId) -> Told {
        Told {
            job_id: job_id.clone(),
            count: 0,
            last: Vec::new(),
            made_from: None,
            added: HashSet::new(),
            held: HashSet::new(),
            removed: HashSet::new(),
            text: None,
            is_begun: false,
        }
    }

    /// Take in the next `event` of the log.
    pub fn follow(&mut self, event: &Object) {
        let kind = event.get("type").and_then(Value::as_str);
        let kind = kind.unwrap_or_default();
        let payload = event.get("payload").unwrap_or(&Value::Null);
        let is_its = payload["jobId"] == self.job_id.as_str();
        let begins = !std::mem::replace(&mut self.is_begun, true);
        let id = |id: &Value| id.as_str().map(str::to_owned);
        match kind {
            YieldCreated::NAME if begins && is_its => {
                self.made_from = id(&payload["generatedFrom"]["resourceId"]);
            }
            MarkAdded::NAME => {
                let annotation = id(&payload["annotation"]["id"]);
                if is_its {
                    self.added.extend(annotation.clone());
                }
                self.held.extend(annotation);
            }
            MarkRemoved::NAME => {
                let annotation = payload["annotationId"].as_str();
                self.removed
                    .extend(annotation.and_then(|annotation| self.held.take(annotation)));
            }
            YieldRepresentationAdded::NAME if is_its && is_text(payload) => {
                self.text = id(&payload["representation"]["checksum"]);
            }
            _ if is_its && tells_of_a_job(kind) => {
                if kind == JobAssigned::NAME {
                    if self.last.is_empty() {
                        self.removed.clear();
                    }
                    self.last.clear();
                }
                self.last.push(event.clone());
                self.count += 1;
            }
            _ => {}
        }
    }

    /// What the log of `resource_id` tells of the job `job_id`, or none for a
    /// resource that has no log. An append hangs on it.
    fn read(
        record: &mut Record,
        resource_id: &str,
        job_id: &JobId,
    ) -> Result<Option<Told>, RecordError> {
        record.ask_resource_to_append(resource_id, |events| {
            let mut told = Told::of(job_id);
            for event in events {
                told.follow(&event?);
            }
            Ok(told.is_begun.then_some(told))
        })
    }

    /// Who took the job last, and what it was given while that attempt is open.
    fn taken(&self) -> Result<Option<Taken>, Refusal> {
        let is = |event: &Object, kinds: &[&str]| {
            let kind = event.get("type").and_then(Value::as_str);
            kind.is_some_and(|kind| kinds.contains(&kind))
        };
        let assigned = self.last.first();
        let Some(assigned) = assigned.filter(|event| is(event, &[JobAssigned::NAME])) else {
            return Ok(None);
        };
        let payload = &assigned["payload"];
        let holder = read_as(payload["holder"].clone(), "who took a recorded job")?;
        let is_over = self.last.iter().any(|event| is(event, &ENDS));
        // Xynolog 26.12 counted no attempts, so nobody holds one of then.
        let is_open = !is_over && payload.get("attempt").is_some();
        let open = is_open
            .then(|| read_as(payload.clone(), "a recorded job:assigned"))
            .transpose()?;
        Ok(Some(Taken { holder, open }))
    }

    /// What was made for the job by now, `resource` being the one it made: none of
    /// a job that the log has no event of.
    fn made(&self, resource: Option<ResourceMade>) -> Result<Option<JobMade>, Refusal> {
        let Some(event) = self.last.last() else {
            return Ok(None);
        };
        let says = |member: &str| event["payload"][member].clone();
        let job_type = read_as(says("jobType"), "the jobType of a recorded job")?;
        let yields = read_as(says("yields"), "what a recorded job yields")?;
        Ok(match (job_type, yields) {
            (JobType::Mark, _) => Some(JobMade::AnnotationsMade(AnnotationsMade {
                annotations: self.added.intersection(&self.held).count() as u64,
            })),
            (JobType::Yield, Some(JobYield::Resource)) => resource.map(JobMade::ResourceMade),
            (JobType::Yield, Some(JobYield::AnchoredText)) => self
                .text
                .clone()
                .map(|anchored_text| JobMade::AnchoredTextMade(AnchoredTextMade { anchored_text })),
            (JobType::Yield, None) => {
                return Err(
                    format!("the log says nothing of what job {} yields", self.job_id).into(),
                );
            }
        })
    }
}

/// The event that made the resource of the job `job_id`, where the job has made
/// one.
pub fn made_by(record: &Record, job_id: &JobId) -> Result<Option<Object>, RecordError> {
    let first = record.resource_events(&resource_of_job(job_id))?.first()?;
    Ok(first.filter(|first| {
        first.get("type") == Some(&json!(YieldCreated::NAME))
            && first["payload"]["jobId"] == job_id.as_str()
    }))
}

/// `event` of a job, as the dispatcher, `user`, has it appended to the log of
/// `resource_id`. One that says how an attempt ended says what was `made` by then,
/// whatever it was sent with.
fn as_recorded(
    resource_id: &ResourceId,
    user: &str,
    event: JobAppendEvent,
    made: Option<JobMade>,
) -> Object {
    let on = Some(resource_id.as_str());
    match event {
        JobAppendEvent::AssignedJobAppend(event) => {
            recorded::<JobAssigned>(on, user, None, &event.payload)
        }
        JobAppendEvent::CancelAcceptedJobAppend(event) => {
            recorded::<JobCancelAccepted>(on, user, None, &event.payload)
        }
        JobAppendEvent::ReleasedJobAppend(event) => {
            recorded::<JobReleased>(on, user, None, &event.payload)
        }
        JobAppendEvent::CompletedJobAppend(event) => {
            let payload = JobCompletedPayload {
                made,
                ..event.payload
            };
            recorded::<JobCompleted>(on, user, None, &payload)
        }
        JobAppendEvent::FailedJobAppend(event) => {
            let payload = JobFailedPayload {
                made,
                ..event.payload
            };
            recorded::<JobFailed>(on, user, None, &payload)
        }
        JobAppendEvent::CancelledJobAppend(event) => {
            let payload = JobCancelledPayload {
                made,
                ..event.payload
            };
            recorded::<JobCancelled>(on, user, None, &payload)
        }
    }
}

/// `job:append`: record what the dispatcher says became of a job, where it knows
/// of all that the log has of the job, and answer how the job stands either way.
pub async fn append(archivist: &Archivist, command: &Object) -> Result<JobAppendOk, Refusal> {
    const CHANNEL: &str = JobAppend::NAME;
    let user = sender(CHANNEL, command)?;
    let JobAppendCommand {
        _user_id: _,
        resource_id,
        job_id,
        after,
        event,
    } = xynolog::read_as(Value::Object(command.clone()))
        .map_err(|fault| Refusal::from(format!("{CHANNEL} is refused: {fault}")))?;
    archivist.holding(|record| {
        let Some(mut told) = Told::read(record, &resource_id, &job_id)? else {
            return Err(Refusal::resource_not_found());
        };
        let resource = made_by(record, &job_id)?
            .map(|made| {
                let name = read_as(made["payload"]["name"].clone(), "a resource's name")?;
                Ok::<_, Refusal>(ResourceMade {
                    resource_id: resource_of_job(&job_id),
                    resource_name: name,
                })
            })
            .transpose()?;
        let making = u64::from(resource.is_some());
        if let Some(event) = event
            && told.count + making == after
        {
            let made = told.made(resource.clone())?;
            let event = as_recorded(&resource_id, user, event, made);
            archivist.append_to(record, vec![event], |stored| {
                stored.iter().for_each(|event| told.follow(event));
            })?;
        }
        Ok(JobAppendOk {
            response: JobAppendOkResponse {
                count: told.count + making,
                made: told.made(resource)?,
                events: read_as(json!(told.last), "a job's recorded events")?,
            },
        })
    })
}

/// The job that a write is for, and the attempt at it that its sender holds.
pub struct ForJob {
    pub job_id: JobId,
    pub attempt: JobAttempt,
}

impl ForJob {
    /// The job a write names, if it names one.
    pub fn named(
        job_id: Option<JobId>,
        attempt: Option<JobAttempt>,
    ) -> Result<Option<ForJob>, Unfit> {
        match (job_id, attempt) {
            (Some(job_id), Some(attempt)) => Ok(Some(ForJob { job_id, attempt })),
            (None, None) => Ok(None),
            _ => Err(Unfit::HalfCited),
        }
    }
}

/// What is written for a job.
#[derive(Clone, Copy)]
pub enum Writes<'a> {
    Annotations,
    /// A resource, for the annotation it names, if it names one.
    Resource {
        annotation: Option<&'a str>,
    },
    AnchoredText,
}

/// Whether a write of `writes` is what the job that was `taken` is for, on the
/// job's own resource, or on the one it made.
fn is_for(taken: &JobAssignedPayload, on_what_it_made: bool, writes: Writes) -> bool {
    match (taken.job_type, taken.yields, writes) {
        (JobType::Mark, _, Writes::Annotations)
        | (JobType::Yield, Some(JobYield::AnchoredText), Writes::AnchoredText) => !on_what_it_made,
        (JobType::Yield, Some(JobYield::Resource), Writes::Resource { annotation }) => {
            !on_what_it_made && annotation == taken.annotation_id.as_deref()
        }
        (JobType::Yield, Some(JobYield::Resource), _) => on_what_it_made,
        _ => false,
    }
}

/// Why a write for a job is refused.
#[derive(Debug)]
pub enum Unfit {
    /// It names a job and no attempt, or an attempt and no job.
    HalfCited,
    /// It makes a resource, and names none it was made from.
    Sourceless,
    Unassigned {
        job_id: JobId,
        resource_id: String,
    },
    HeldBy {
        job_id: JobId,
        holder: UserId,
        writer: String,
    },
    NotOpen {
        job_id: JobId,
        attempt: JobAttempt,
    },
    NotForThis {
        job_id: JobId,
        resource_id: String,
    },
    /// The job has made its resource, and this is another.
    MadeAnother {
        job_id: JobId,
        resource_id: ResourceId,
    },
}

impl Unfit {
    /// The refusal of a command sent on `channel`.
    pub fn of_a_command(&self, channel: &str) -> String {
        match self {
            Unfit::HalfCited => archivist_messages_refusals_job_half_cited(channel),
            Unfit::Sourceless => archivist_messages_refusals_sourceless_create(),
            Unfit::Unassigned {
                job_id,
                resource_id,
            } => archivist_messages_refusals_unassigned_job(channel, job_id, resource_id),
            Unfit::HeldBy {
                job_id,
                holder,
                writer,
            } => archivist_messages_refusals_not_the_holder(channel, job_id, holder, writer),
            Unfit::NotOpen { job_id, attempt } => archivist_messages_refusals_attempt_not_open(
                channel,
                &attempt.0.to_string(),
                job_id,
            ),
            Unfit::NotForThis {
                job_id,
                resource_id,
            } => archivist_messages_refusals_job_not_for_this(channel, job_id, resource_id),
            Unfit::MadeAnother {
                job_id,
                resource_id,
            } => archivist_messages_refusals_job_made_another(channel, job_id, resource_id),
        }
    }

    /// The refusal of an anchored text.
    pub fn of_a_text(&self) -> String {
        match self {
            Unfit::HalfCited => archivist_messages_http_representation_text_half_cited(),
            Unfit::Unassigned {
                job_id,
                resource_id,
            } => archivist_messages_http_representation_text_unassigned(resource_id, job_id),
            Unfit::HeldBy {
                job_id,
                holder,
                writer,
            } => archivist_messages_http_representation_text_not_the_holder(job_id, holder, writer),
            Unfit::NotOpen { job_id, attempt } => {
                archivist_messages_http_representation_text_attempt_not_open(
                    &attempt.0.to_string(),
                    job_id,
                )
            }
            Unfit::NotForThis {
                job_id,
                resource_id,
            } => archivist_messages_http_representation_text_of_another_job(job_id, resource_id),
            Unfit::Sourceless | Unfit::MadeAnother { .. } => {
                unreachable!("an anchored text makes no resource")
            }
        }
    }
}

/// Why nothing is written.
#[derive(Debug)]
pub enum NotWritten {
    ForItsJob(Unfit),
    Refused(Refusal),
}

impl From<Unfit> for NotWritten {
    fn from(why: Unfit) -> NotWritten {
        NotWritten::ForItsJob(why)
    }
}

impl<E: Into<Refusal>> From<E> for NotWritten {
    fn from(why: E) -> NotWritten {
        NotWritten::Refused(why.into())
    }
}

impl NotWritten {
    /// The refusal of a command sent on `channel`.
    pub fn of_a_command(self, channel: &str) -> Refusal {
        match self {
            NotWritten::ForItsJob(why) => why.of_a_command(channel).into(),
            NotWritten::Refused(refusal) => refusal,
        }
    }
}

/// Whom a write for a job is done for, and what the log of the resource it is on
/// tells of the job.
pub struct Admitted {
    pub requester: UserId,
    pub on: Told,
}

/// Hold a write of `writes` for `job`, sent by `writer`, to what the record has of
/// the job. It is on `resource_id`, or, where it makes a resource, that is the one
/// it is made from.
pub fn admitted(
    record: &mut Record,
    job: &ForJob,
    writer: &str,
    resource_id: &str,
    writes: Writes,
) -> Result<Admitted, NotWritten> {
    let ForJob { job_id, attempt } = job;
    let on = Told::read(record, resource_id, job_id)?.unwrap_or_else(|| Told::of(job_id));
    let taken = match &on.made_from {
        Some(source) => match Told::read(record, source, job_id)? {
            Some(told) => told.taken()?,
            None => None,
        },
        None => on.taken()?,
    };
    let Some(Taken { holder, open }) = taken else {
        return Err(Unfit::Unassigned {
            job_id: job_id.clone(),
            resource_id: resource_id.to_owned(),
        }
        .into());
    };
    if holder.as_str() != writer {
        return Err(Unfit::HeldBy {
            job_id: job_id.clone(),
            holder,
            writer: writer.to_owned(),
        }
        .into());
    }
    let Some(taken) = open.filter(|open| open.attempt == *attempt) else {
        return Err(Unfit::NotOpen {
            job_id: job_id.clone(),
            attempt: *attempt,
        }
        .into());
    };
    if !is_for(&taken, on.made_from.is_some(), writes) {
        return Err(Unfit::NotForThis {
            job_id: job_id.clone(),
            resource_id: resource_id.to_owned(),
        }
        .into());
    }
    Ok(Admitted {
        requester: taken.requester,
        on,
    })
}

#[cfg(test)]
pub mod testing {
    //! A job as the dispatcher has the log tell of it, for the tests of what is
    //! written for one.

    use super::append;
    use crate::archivist::Archivist;
    use serde_json::{Value, json};
    use xynolog_archivist_record::Object;

    pub const DISPATCHER: &str = "did:web:kb.example:agents:xynolog-dispatcher";
    const REQUESTER: &str = "did:web:kb.example:users:alice%40kb.example";

    fn object(value: Value) -> Object {
        let Value::Object(object) = value else {
            unreachable!("a command is an object")
        };
        object
    }

    /// The dispatcher's `job:append` of `event` of the job, after `after` of its
    /// events: the answer.
    pub async fn append_after(
        archivist: &Archivist,
        resource_id: &str,
        job_id: &str,
        after: u64,
        event: Option<Value>,
    ) -> Value {
        let mut command = json!({
            "_userId": DISPATCHER,
            "resourceId": resource_id,
            "jobId": job_id,
            "after": after,
        });
        if let Some(event) = event {
            command["event"] = event;
        }
        let answered = append(archivist, &object(command)).await;
        json!(answered.expect("the dispatcher is answered").response)
    }

    /// How the job stands by the log.
    pub async fn stands(archivist: &Archivist, resource_id: &str, job_id: &str) -> Value {
        append_after(archivist, resource_id, job_id, 0, None).await
    }

    /// `kind` of the job is appended, with the members `payload` holds: the answer.
    pub async fn appended(
        archivist: &Archivist,
        resource_id: &str,
        job_id: &str,
        kind: &str,
        mut payload: Value,
    ) -> Value {
        let after = stands(archivist, resource_id, job_id).await["count"].as_u64();
        let after = after.expect("a count");
        payload["jobId"] = json!(job_id);
        let event = json!({ "type": kind, "payload": payload });
        let answer = append_after(archivist, resource_id, job_id, after, Some(event)).await;
        assert_eq!(answer["count"], json!(after + 1), "{answer}");
        answer
    }

    /// `holder` takes the job, which does what `does` says: the attempt.
    pub async fn taken(
        archivist: &Archivist,
        resource_id: &str,
        job_id: &str,
        holder: &str,
        does: Value,
    ) -> u64 {
        let before = stands(archivist, resource_id, job_id).await;
        let last = before["events"][0]["payload"]["attempt"].as_u64();
        let attempt = last.map_or(1, |last| last + 1);
        let mut payload = does;
        payload["attempt"] = json!(attempt);
        payload["holder"] = json!(holder);
        payload["requester"] = json!(REQUESTER);
        appended(archivist, resource_id, job_id, "job:assigned", payload).await;
        attempt
    }

    /// What `kind`, which ends the last attempt of the job that `stands` so, says.
    pub fn ending(stands: &Value, kind: &str) -> Value {
        let mut payload = stands["events"][0]["payload"].clone();
        let said = payload.as_object_mut().expect("a payload is an object");
        let requester = said.remove("requester");
        match kind {
            "job:failed" => {
                payload["error"] = json!("the model was unavailable");
                payload["willRetry"] = json!(true);
            }
            "job:cancelled" => {
                payload["requester"] = json!(requester);
                payload["cancelRequestedBy"] = json!(REQUESTER);
            }
            _ => {}
        }
        payload
    }

    /// The last attempt of the job ends with `kind`: the answer.
    pub async fn over(archivist: &Archivist, resource_id: &str, job_id: &str, kind: &str) -> Value {
        let stands = stands(archivist, resource_id, job_id).await;
        appended(archivist, resource_id, job_id, kind, ending(&stands, kind)).await
    }
}

#[cfg(test)]
mod tests {
    use super::Told;
    use serde_json::{Value, json};
    use xynolog::channels::{Channel, JobAssigned, MarkAdded, MarkRemoved, YieldCreated};
    use xynolog_archivist_record::Object;

    #[test]
    fn a_removal_during_a_job_is_one_of_what_was_held_since_it_was_first_taken() {
        let event = |kind: &str, payload: Value| -> Object {
            let Value::Object(event) = json!({ "type": kind, "payload": payload }) else {
                unreachable!("an event is an object")
            };
            event
        };
        let made = event(
            YieldCreated::NAME,
            json!({ "jobId": "job-1", "generatedFrom": { "resourceId": "res-1" } }),
        );
        let added = event(MarkAdded::NAME, json!({ "annotation": { "id": "ann-1" } }));
        let removed = event(MarkRemoved::NAME, json!({ "annotationId": "ann-1" }));
        let taken = event(JobAssigned::NAME, json!({ "jobId": "job-1" }));
        let another = event(JobAssigned::NAME, json!({ "jobId": "job-2" }));
        let bare = event(MarkRemoved::NAME, Value::Null);
        for (events, during) in [
            (vec![&taken, &added], false),
            (vec![&taken, &added, &bare], false),
            (vec![&added, &taken, &removed], true),
            (vec![&added, &taken, &removed, &taken], true),
            (vec![&added, &another, &taken, &removed], true),
            (vec![&made, &added, &removed], true),
            (vec![&added, &removed, &taken], false),
            (vec![&added, &another, &removed, &taken], false),
            (vec![&added, &removed, &taken, &removed], false),
        ] {
            let mut told = Told::of(&"job-1".parse().expect("an id"));
            events.iter().for_each(|event| told.follow(event));
            let expected: &[&str] = if during { &["ann-1"] } else { &[] };
            assert_eq!(
                told.removed,
                expected.iter().map(|id| (*id).to_owned()).collect(),
                "{events:?}"
            );
        }
    }
}
