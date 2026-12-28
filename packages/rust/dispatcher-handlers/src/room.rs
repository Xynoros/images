//! How large a job can get (JOBS.md § The job record). One is admitted where a
//! message can carry it with all that it can gain by its end, and what its
//! holder says of it is kept as far as that leaves room for.

use crate::message::{message, written};
use xynolog::channels::{Channel, JobTake, Request, Response};
use xynolog::job_description::{JobRequest, job_description};
use xynolog::types::{
    Job, JobRecord, JobResult, JobRunning, JobTakeReply, MarkJobParams, YieldJobRequest,
};

/// How many bytes a job can gain by its end, but for what is said of each of
/// its units and for the name of the resource it makes: who holds it and who
/// had it, when, why its last attempt failed, who asked for it to stop, what
/// was made, and `SAID` for its progress and again for its result. The longest
/// `error` alone, each of its characters escaped, is 12,000.
const GAINED: usize = 32 * 1024;

/// How many bytes a report of progress may be, or a result, but for what it
/// says of each unit.
const SAID: usize = 4 * 1024;

/// How many bytes a checkpoint, a report of progress or a result says of a
/// unit at most, but for the unit's name.
const SAID_OF_A_UNIT: usize = 256;

/// How often a checkpoint names a unit: as finished, and by its cursor.
const IN_A_CHECKPOINT: usize = 2;

/// How often a report of progress does: as the one in hand, in what is said of
/// that, and among those that are finished.
const IN_PROGRESS: usize = 3;

/// How often a result does: with what was found for it.
const IN_A_RESULT: usize = 1;

/// How many bytes there are for what is said of these units, by something that
/// names each this `often`.
fn said_of(units: &[String], often: usize) -> usize {
    units
        .iter()
        .map(|unit| written(unit) * often + SAID_OF_A_UNIT)
        .sum()
}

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
    let units = units_of(&record.job);
    let said: usize = [IN_A_CHECKPOINT, IN_PROGRESS, IN_A_RESULT]
        .into_iter()
        .map(|often| said_of(&units, often))
        .sum();
    carried + GAINED + said + name_to_come(&record.job)
}

/// How many bytes the name is of the resource the job makes, which is the
/// title it was asked for under.
fn name_to_come(job: &Job) -> usize {
    match job_description(job) {
        Ok(JobRequest::Yield(YieldJobRequest::GenerationJobRequest(asked))) => {
            written(&asked.title)
        }
        Ok(_) | Err(_) => 0,
    }
}

/// The units a job is finished in (JOBS.md § Checkpoints): a linking job's
/// entity types, a tagging job's categories, and any other `mark` job's
/// motivation. A `yield` job has none.
pub fn units_of(job: &Job) -> Vec<String> {
    units_in(job_description(job).ok().as_ref())
}

fn units_in(asked: Option<&JobRequest>) -> Vec<String> {
    let Some(JobRequest::Mark(params)) = asked else {
        return Vec::new();
    };
    match params {
        MarkJobParams::LinkingJobParams(linking) => linking.entity_types.clone(),
        MarkJobParams::TaggingJobParams(tagging) => tagging.categories.clone(),
        MarkJobParams::HighlightingJobParams(params) => vec![params.motivation.as_str().to_owned()],
        MarkJobParams::CommentingJobParams(params) => vec![params.motivation.as_str().to_owned()],
        MarkJobParams::AssessingJobParams(params) => vec![params.motivation.as_str().to_owned()],
    }
}

/// How many bytes a report of its progress may be, of a job that was `asked`
/// for so; or of one whose parameters are not its type's.
pub fn room_for_progress(asked: Option<&JobRequest>) -> usize {
    SAID + said_of(&units_in(asked), IN_PROGRESS)
}

/// Whether the job has room for this result.
pub fn has_room_for_result(job: &JobRunning, result: &JobResult) -> bool {
    written(result) <= SAID + said_of(&units_of(&job.clone().into()), IN_A_RESULT)
}
