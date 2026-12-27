//! Admitting a job, whoever asked for it (JOBS.md § `job:create`,
//! § `job:ask`): the checks, in order, the first that fails being the refusal;
//! the resource the job is recorded under; the two vocabulary reads; the
//! record admitted; and what workers are woken for it with.
//!
//! A job description is its `jobType` and its parameters. What the dispatcher
//! holds (`JobParams`) is those parameters as they came, and beside them what
//! it adds, each a property of its own: the resource the job is about, for a
//! tagging job the schema its `schemaId` names, so that whoever holds the job
//! needs no registry, and for a `yield` job whose context focuses on an
//! annotation that annotation's id. Workers are woken with the description
//! alone, without the job's input.

use crate::clock::now;
use crate::record::stated;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value};
use std::future::Future;
use std::sync::LazyLock;
use xynolog::service_tables::jobs_budgets;
use xynolog::service_texts::{
    dispatcher_messages_refusals_create_without_user,
    dispatcher_messages_refusals_entity_type_not_registered,
    dispatcher_messages_refusals_tag_schema_not_registered,
    dispatcher_messages_refusals_yield_parameter,
};
use xynolog::types::{
    CommandErrorCode, GatheredContextFocus, GenerationJobParams, JobAskCommand, JobCreateCommand,
    JobId, JobMetadata, JobParams, JobPending, JobPendingStatus, JobQueuedEvent, JobRule, JobType,
    JobYield, JobsBudgets, MarkJobParams, MarkJobQueuedEvent, TagSchema, UserId, YieldJobParams,
    YieldJobQueuedEvent,
};

/// A job refused: its message, and a code when the reason has one.
#[derive(Debug, Clone, PartialEq)]
pub struct Refusal {
    pub message: String,
    pub code: Option<CommandErrorCode>,
}

impl Refusal {
    pub fn new(message: impl Into<String>) -> Refusal {
        Refusal {
            message: message.into(),
            code: None,
        }
    }
}

/// The knowledge base's vocabulary, read afresh for each job that needs it:
/// the Archivist answers both reads over the bus. A read that fails is the
/// refusal, with its code.
pub trait Vocabulary: Send + Sync + 'static {
    fn entity_types(&self) -> impl Future<Output = Result<Vec<String>, Refusal>> + Send;
    fn tag_schemas(&self) -> impl Future<Output = Result<Vec<TagSchema>, Refusal>> + Send;
}

/// Refuses entity types the knowledge base does not register, naming each.
async fn registered(requested: &[String], reads: &impl Vocabulary) -> Result<(), Refusal> {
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

/// What a job's record says of who asked for it, and as what.
struct Asked {
    id: JobId,
    /// Whom the job is for.
    user_id: UserId,
    /// The rule that asked for it; none where whom it is for did.
    rule: Option<JobRule>,
}

/// `payload` as the command its channel carries.
fn read<C: DeserializeOwned>(payload: &Value, channel: &str, schema: &str) -> Result<C, Refusal> {
    serde_json::from_value(payload.clone())
        .map_err(|error| Refusal::new(format!("a {channel} that is not a {schema}: {error}")))
}

/// The job a `job:create` asks for, or why it is refused.
pub async fn admit(payload: Value, reads: &impl Vocabulary) -> Result<JobPending, Refusal> {
    let command: JobCreateCommand = read(&payload, "job:create", "JobCreateCommand")?;
    let by = match &command {
        JobCreateCommand::MarkJobCreateCommand(mark) => &mark._user_id,
        JobCreateCommand::YieldJobCreateCommand(yielding) => &yielding._user_id,
    };
    let Some(user_id) = by.clone() else {
        return Err(Refusal::new(
            dispatcher_messages_refusals_create_without_user(),
        ));
    };
    let asked = Asked {
        id: JobId::new(format!("job-{}", uuid::Uuid::new_v4().simple()))
            .expect("`job-` and 32 hex digits is a JobId"),
        user_id,
        rule: None,
    };
    described(asked, command, payload, reads).await
}

/// The job a `job:ask` asks for, or why it is refused: as the same
/// `job:create` would be. It is for whoever the ask names, and who sent the
/// ask is written nowhere.
pub async fn admit_asked(
    mut payload: Value,
    reads: &impl Vocabulary,
) -> Result<JobPending, Refusal> {
    let command: JobAskCommand = read(&payload, "job:ask", "JobAskCommand")?;
    let asked = Asked {
        id: command.job_id,
        user_id: command.requester,
        rule: Some(command.rule),
    };
    described(asked, command.job, payload["job"].take(), reads).await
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

/// The job of this description, read as `command` and stated as `job`, asked
/// for as `asked` says; or why it is refused.
async fn described(
    asked: Asked,
    command: JobCreateCommand,
    mut job: Value,
    reads: &impl Vocabulary,
) -> Result<JobPending, Refusal> {
    // Held as they came: what a claim hands over is what was asked for, whole.
    let Value::Object(params) = job["params"].take() else {
        unreachable!("the parameters of a command that was read are an object");
    };
    let (job_type, yields, resource_id, annotation_id, schema) = match command {
        JobCreateCommand::MarkJobCreateCommand(mark) => {
            // The schema a tagging job's `schemaId` names; no other job has one.
            let schema = match &mark.params {
                MarkJobParams::LinkingJobParams(linking) => {
                    registered(&linking.entity_types, reads).await?;
                    None
                }
                MarkJobParams::TaggingJobParams(tagging) => {
                    let schemas = reads.tag_schemas().await?;
                    let Some(schema) = schemas.into_iter().find(|s| s.id == tagging.schema_id)
                    else {
                        return Err(Refusal::new(
                            dispatcher_messages_refusals_tag_schema_not_registered(
                                &tagging.schema_id,
                            ),
                        ));
                    };
                    Some(schema)
                }
                MarkJobParams::HighlightingJobParams(_)
                | MarkJobParams::CommentingJobParams(_)
                | MarkJobParams::AssessingJobParams(_) => None,
            };
            (JobType::Mark, None, mark.resource_id, None, schema)
        }
        JobCreateCommand::YieldJobCreateCommand(yielding) => match yielding.params {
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
                let (resource_id, annotation_id) = match generation.context.focus {
                    GatheredContextFocus::Resource(focus) => (focus.resource.id, None),
                    GatheredContextFocus::Annotation(focus) => {
                        (focus.source_resource.id, Some(focus.annotation.id))
                    }
                };
                let yields = Some(JobYield::Resource);
                (JobType::Yield, yields, resource_id, annotation_id, None)
            }
            YieldJobParams::AnchoredTextJobParams(_) => {
                let Some(resource_id) = yielding.resource_id else {
                    return Err(Refusal::new(
                        "a job that yields an anchored text names no resourceId",
                    ));
                };
                let yields = Some(JobYield::AnchoredText);
                (JobType::Yield, yields, resource_id, None, None)
            }
        },
    };

    Ok(JobPending {
        status: JobPendingStatus::Pending,
        metadata: JobMetadata {
            id: asked.id,
            r#type: job_type,
            user_id: asked.user_id,
            rule: asked.rule,
            created: now(),
            revision: 1,
            retry_count: 0,
            max_retries: budget(job_type, yields),
            completed_units: None,
            unit_cursors: None,
        },
        params: JobParams {
            resource_id,
            annotation_id,
            schema,
            rest: params,
        },
    })
}

/// What workers are woken for a job with (JOBS.md § `job:queued`): its
/// description less its input. A `mark` job's parameters are given whole; a
/// `yield` job's are the ones its request names, which its context is not.
/// It is also what a claim's filters are matched against.
pub fn wake_up(
    metadata: &JobMetadata,
    params: &JobParams,
) -> Result<JobQueuedEvent, serde_json::Error> {
    let (job_id, resource_id, user_id) = (
        metadata.id.clone(),
        params.resource_id.clone(),
        metadata.user_id.clone(),
    );
    Ok(match metadata.r#type {
        JobType::Mark => {
            MarkJobQueuedEvent::new(job_id, resource_id, user_id, stated(params)?).into()
        }
        JobType::Yield => {
            YieldJobQueuedEvent::new(job_id, resource_id, user_id, stated(params)?).into()
        }
    })
}
