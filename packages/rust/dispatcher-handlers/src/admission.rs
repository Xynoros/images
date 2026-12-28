//! Admitting a job, whoever asked for it (JOBS.md § `job:create`,
//! § `job:ask`): the checks, in order, the first that fails being the refusal;
//! the resource the job is recorded under; the two vocabulary reads; the id a
//! job has by what is asked for; and the record admitted.
//!
//! A job description is its `jobType` and its parameters. What the dispatcher
//! holds (`JobParams`) is those parameters as they came, and beside them what
//! it adds, each a property of its own: the resource the job is about, for a
//! tagging job the schema its `schemaId` names, so that whoever holds the job
//! needs no registry, and for a `yield` job whose context focuses on an
//! annotation that annotation's id. The `context` itself stands beside the
//! job, for its holder alone.

use crate::archivist::Archivist;
use crate::clock::now;
use crate::message::{message, written};
use crate::refusal::Refusal;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value};
use sha2::{Digest, Sha256};
use std::sync::LazyLock;
use xynolog::channels::{Channel, JobAsk, JobCreate, JobTake, Request, Response};
use xynolog::job_description::{JobRequest, job_description};
use xynolog::service_tables::jobs_budgets;
use xynolog::service_texts::{
    dispatcher_messages_refusals_entity_type_not_registered,
    dispatcher_messages_refusals_job_too_large,
    dispatcher_messages_refusals_tag_schema_not_registered,
    dispatcher_messages_refusals_without_user, dispatcher_messages_refusals_yield_parameter,
};
use xynolog::types::{
    GatheredContextFocus, GenerationJobParams, Job, JobAskCommand, JobCreateCommand,
    JobDescription, JobId, JobMetadata, JobParams, JobPending, JobRecord, JobRule, JobTakeReply,
    JobType, JobYield, JobsBudgets, MarkJobParams, ResourceId, UserId, YieldJobParams,
};

/// Refuses entity types the knowledge base does not register, naming each.
async fn registered(requested: &[String], reads: &impl Archivist) -> Result<(), Refusal> {
    let registered = reads.entity_types().await?;
    let unknown: Vec<&str> = requested
        .iter()
        .filter(|name| !registered.contains(name))
        .map(String::as_str)
        .collect();
    if unknown.is_empty() {
        Ok(())
    } else {
        Err(Refusal::new(
            dispatcher_messages_refusals_entity_type_not_registered(&unknown.join(", ")),
        ))
    }
}

/// Refuses the parameters a job for a resource was given that it does not
/// take: the ones its type does not name. Its schema is open, so the gateway admits
/// them; any other job's is closed, and one of those never arrives.
fn taken(given: &Map<String, Value>, params: &GenerationJobParams) -> Result<(), Refusal> {
    let named = serde_json::to_value(params).expect("a yield job's parameters serialize");
    let unknown: Vec<&str> = given
        .keys()
        .filter(|name| named.get(name.as_str()).is_none())
        .map(String::as_str)
        .collect();
    if unknown.is_empty() {
        Ok(())
    } else {
        Err(Refusal::new(dispatcher_messages_refusals_yield_parameter(
            &unknown.join(", "),
        )))
    }
}

/// What the id of a job comes from.
enum Id {
    /// The key its asker's client made for the ask.
    OfTheAsk(String),
    /// Whoever asks has made it.
    Made(JobId),
}

/// What a job's record says of who asked for it, and as what.
struct Asked {
    id: Id,
    /// Whom the job is for.
    user_id: UserId,
    /// Whom it is asked of by name, if of anybody.
    asked_of: Option<UserId>,
    /// The rule that asked for it; none where whom it is for did.
    rule: Option<JobRule>,
}

/// `payload` as the command its channel carries.
fn read<C: DeserializeOwned>(payload: &Value, channel: &str, schema: &str) -> Result<C, Refusal> {
    serde_json::from_value(payload.clone())
        .map_err(|error| Refusal::new(format!("a {channel} that is not a {schema}: {error}")))
}

/// The id of the job that `requester` asks for about a resource, under the key
/// their client made for the ask: so one that is sent twice is one job, and
/// nobody can ask under the id of somebody else's. Protocol's
/// `jobs/id-cases.json` holds it.
pub fn job_id(requester: &UserId, resource_id: &ResourceId, key: &str) -> JobId {
    let digits: String = Sha256::digest(format!("{requester}\n{resource_id}\n{key}"))[..16]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    JobId::new(format!("job-{digits}")).expect("`job-` and 32 hex digits is a JobId")
}

/// The job a `job:create` asks for, or why it is refused. A message may be
/// `largest` bytes.
pub async fn admit(
    payload: Value,
    reads: &impl Archivist,
    largest: usize,
) -> Result<JobRecord, Refusal> {
    let command: JobCreateCommand = read(&payload, JobCreate::NAME, "JobCreateCommand")?;
    let Some(user_id) = command._user_id else {
        return Err(Refusal::new(dispatcher_messages_refusals_without_user(
            JobCreate::NAME,
        )));
    };
    let asked = Asked {
        id: Id::OfTheAsk(command.key),
        user_id,
        asked_of: command.asked_of,
        rule: None,
    };
    described(asked, command.job, params_in(payload), reads, largest).await
}

/// The job a `job:ask` asks for, or why it is refused: as the same
/// `job:create` would be. It is for whoever the ask names, and who sent the
/// ask is written nowhere.
pub async fn admit_asked(
    payload: Value,
    reads: &impl Archivist,
    largest: usize,
) -> Result<JobRecord, Refusal> {
    let command: JobAskCommand = read(&payload, JobAsk::NAME, "JobAskCommand")?;
    let asked = Asked {
        id: Id::Made(command.job_id),
        user_id: command.requester,
        asked_of: None,
        rule: Some(command.rule),
    };
    described(asked, command.job, params_in(payload), reads, largest).await
}

/// The parameters of the job a command describes, as they came: whoever holds
/// the job is given what was asked for, whole.
fn params_in(mut payload: Value) -> Map<String, Value> {
    match payload["job"]["params"].take() {
        Value::Object(params) => params,
        _ => unreachable!("the parameters of a command that was read are an object"),
    }
}

/// The retry budget of a kind of job.
fn budget(job_type: JobType, yields: Option<JobYield>) -> u64 {
    static BUDGETS: LazyLock<JobsBudgets> =
        LazyLock::new(|| jobs_budgets().expect("the SDK holds the table of the retry budgets"));
    BUDGETS
        .budgets
        .iter()
        .find(|row| row.job_type == job_type && row.yields == yields)
        .expect("the table has a row for each kind of job")
        .max_retries
}

/// The job of this description, whose parameters came as `params`, asked for
/// as `asked` says; or why it is refused.
async fn described(
    asked: Asked,
    job: JobDescription,
    mut params: Map<String, Value>,
    reads: &impl Archivist,
    largest: usize,
) -> Result<JobRecord, Refusal> {
    let mut about;
    let (job_type, yields, context) = match job {
        JobDescription::MarkJobDescription(mark) => {
            about = JobParams::new(mark.resource_id);
            match &mark.params {
                MarkJobParams::LinkingJobParams(linking) => {
                    registered(&linking.entity_types, reads).await?;
                }
                MarkJobParams::TaggingJobParams(tagging) => {
                    let schemas = reads.tag_schemas().await?;
                    let named = schemas.into_iter().find(|s| s.id == tagging.schema_id);
                    about.schema = Some(named.ok_or_else(|| {
                        Refusal::new(dispatcher_messages_refusals_tag_schema_not_registered(
                            &tagging.schema_id,
                        ))
                    })?);
                }
                MarkJobParams::HighlightingJobParams(_)
                | MarkJobParams::CommentingJobParams(_)
                | MarkJobParams::AssessingJobParams(_) => {}
            }
            (JobType::Mark, None, None)
        }
        JobDescription::YieldJobDescription(yielding) => match yielding.params {
            YieldJobParams::GenerationJobParams(generation) => {
                if yielding.resource_id.is_some() {
                    return Err(Refusal::new(
                        "a job that yields a resource names a resourceId, and is about its context's",
                    ));
                }
                taken(&params, &generation)?;
                if let Some(requested) = generation.entity_types.as_deref()
                    && !requested.is_empty()
                {
                    registered(requested, reads).await?;
                }
                // The focus rule: the resource a gathered context is about.
                match &generation.context.focus {
                    GatheredContextFocus::Resource(focus) => {
                        about = JobParams::new(focus.resource.id.clone());
                    }
                    GatheredContextFocus::Annotation(focus) => {
                        about = JobParams::new(focus.source_resource.id.clone());
                        about.annotation_id = Some(focus.annotation.id.clone());
                    }
                }
                params.remove("context");
                let context = Some(generation.context);
                (JobType::Yield, Some(JobYield::Resource), context)
            }
            YieldJobParams::AnchoredTextJobParams(_) => {
                about = JobParams::new(yielding.resource_id.ok_or_else(|| {
                    Refusal::new("a job that yields an anchored text names no resourceId")
                })?);
                (JobType::Yield, Some(JobYield::AnchoredText), None)
            }
        },
    };
    about.rest = params;

    let id = match asked.id {
        Id::OfTheAsk(key) => job_id(&asked.user_id, &about.resource_id, &key),
        Id::Made(id) => id,
    };
    let record = JobRecord {
        context,
        ..JobRecord::new(
            JobPending::new(
                JobMetadata {
                    rule: asked.rule,
                    asked_of: asked.asked_of,
                    ..JobMetadata::new(
                        id,
                        job_type,
                        asked.user_id,
                        now(),
                        1,
                        0,
                        budget(job_type, yields),
                    )
                },
                about,
            )
            .into(),
            0,
        )
    };
    if at_its_largest(&record) > largest {
        return Err(Refusal::new(dispatcher_messages_refusals_job_too_large()));
    }
    Ok(record)
}

/// How many bytes a job can gain by its end, but for what it gains for each of
/// its units: who holds it and who had it, when, its progress, why its last
/// attempt failed, who asked for it to stop, what was made and its result. The
/// longest `error` alone, each of its characters escaped, is 12,000.
const GAINED: usize = 32 * 1024;

/// How many bytes it can gain for each unit, but for the unit's name: a cursor,
/// and what its progress and its result say of the unit.
const GAINED_PER_UNIT: usize = 768;

/// How often a unit is named by then: as finished, by its cursor, as the one
/// in hand and in what is said of that, among those progress has finished, and
/// in the result.
const NAMED: usize = 6;

/// How many bytes the largest message is that will carry the job: the answer
/// to whoever holds it, with its `context` and with all it can gain by its
/// end.
pub fn at_its_largest(record: &JobRecord) -> usize {
    let given = JobTakeReply {
        context: record.context.clone(),
        ..JobTakeReply::new(true, record.job.clone())
    };
    let channel = <<JobTake as Request>::Result as Channel>::NAME;
    let correlation_id = uuid::Uuid::nil().to_string();
    let carried = message(
        channel,
        &Response { response: given },
        Some(&correlation_id),
    );
    let units: usize = units_of(&record.job)
        .iter()
        .map(|unit| written(unit) * NAMED + GAINED_PER_UNIT)
        .sum();
    carried + GAINED + units
}

/// The units a job is finished in (JOBS.md § Checkpoints): a linking job's
/// entity types, a tagging job's categories, and any other `mark` job's
/// motivation. A `yield` job has none.
fn units_of(job: &Job) -> Vec<String> {
    let Ok(JobRequest::Mark(params)) = job_description(job) else {
        return Vec::new();
    };
    match params {
        MarkJobParams::LinkingJobParams(linking) => linking.entity_types,
        MarkJobParams::TaggingJobParams(tagging) => tagging.categories,
        MarkJobParams::HighlightingJobParams(params) => vec![params.motivation.as_str().to_owned()],
        MarkJobParams::CommentingJobParams(params) => vec![params.motivation.as_str().to_owned()],
        MarkJobParams::AssessingJobParams(params) => vec![params.motivation.as_str().to_owned()],
    }
}
