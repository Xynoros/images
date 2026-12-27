//! The twelve channels the dispatcher answers (JOBS.md § Channels): each frame
//! decoded as its channel's command, and answered with the reply it owes, the
//! operation's result or its failure. What changes a job takes its turn in the
//! line (`crate::line`), in the order the frames came. What only reads is
//! answered beside it.

use crate::admission::{admit, admit_asked};
use crate::archivist::Archivist;
use crate::line::{Answer, Asked, InLine};
use crate::message::{message, written};
use crate::queue::{JobQueue, QueueError};
use crate::record::place_of;
use crate::refusal::Refusal;
use futures::future::BoxFuture;
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value, json};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::mpsc::UnboundedSender;
use tokio::sync::oneshot;
use tokio::time::Instant;
use xynolog::bus::heard;
use xynolog::channels::{
    Channel, JobAnnounce, JobAsk, JobCancelRequested, JobCheckpoint, JobClaim, JobCreate,
    JobListRequested, JobRegisterWorkers, JobReportProgress, JobSettle, JobStatusRequested,
    JobTake, JobWorkersRequested, Request, Response,
};
use xynolog::service_texts::{
    dispatcher_messages_refusals_job_not_found, dispatcher_messages_refusals_list_not_sent,
    dispatcher_messages_refusals_no_answer_in_time, dispatcher_messages_refusals_without_user,
};
use xynolog::transport::Frame;
use xynolog::types::{
    CommandError, CommandErrorCode, Fault, FrameRefusal, Job, JobAnnouncement, JobCancelRequest,
    JobCheckpointCommand, JobClaimCommand, JobId, JobListRequest, JobListResponse, JobListResult,
    JobPosition, JobRecord, JobRegisterWorkersCommand, JobReportProgressCommand, JobSettleCommand,
    JobStatusRequest, JobTakeCommand, JobWorkersResultResponse, TraceCarrier, UserId,
};
use xynolog_core::jobs::params_of;

/// The channels the dispatcher subscribes to and answers. Each is named, here
/// and in `take_in`, by its type, which exists only for a channel the bus
/// registry declares.
pub const COMMANDS: [&str; 12] = [
    JobCreate::NAME,
    JobAsk::NAME,
    JobTake::NAME,
    JobClaim::NAME,
    JobSettle::NAME,
    JobCancelRequested::NAME,
    JobRegisterWorkers::NAME,
    JobWorkersRequested::NAME,
    JobReportProgress::NAME,
    JobCheckpoint::NAME,
    JobStatusRequested::NAME,
    JobListRequested::NAME,
];

/// A frame the dispatcher sends: on `channel`, correlated when it answers a
/// request.
#[derive(Debug, Clone, PartialEq)]
pub struct Reply {
    pub channel: &'static str,
    pub payload: Map<String, Value>,
    pub correlation_id: Option<String>,
    /// The job it is about, for the log to name when it cannot be sent.
    pub job_id: Option<JobId>,
}

impl Reply {
    /// How a job stands, told to everyone.
    pub fn announcing(announcement: &JobAnnouncement) -> Reply {
        Reply {
            channel: JobAnnounce::NAME,
            payload: object(announcement),
            correlation_id: None,
            job_id: Some(announcement.job_id.clone()),
        }
    }

    /// Whether a message of `largest` bytes can carry it.
    pub fn fits(&self, largest: usize) -> bool {
        message(self.channel, &self.payload, self.correlation_id.as_deref()) <= largest
    }

    /// What is sent in this reply's place when it could not be, for `why`: of
    /// a page of jobs, the failure that says so (JOBS.md
    /// § `job:list-requested`). Nothing is for any other.
    pub fn unsent(&self, why: &str) -> Option<Reply> {
        let refusal = Refusal::new(dispatcher_messages_refusals_list_not_sent(why));
        (self.channel == PAGE)
            .then(|| refused::<JobListRequested>(refusal, self.correlation_id.clone(), None))
    }
}

fn object(value: &impl Serialize) -> Map<String, Value> {
    match serde_json::to_value(value) {
        Ok(Value::Object(fields)) => fields,
        _ => unreachable!("a reply payload serializes as an object"),
    }
}

/// `C`'s failure.
fn refused<C: Request>(
    refusal: Refusal,
    correlation_id: Option<String>,
    job_id: Option<JobId>,
) -> Reply {
    Reply {
        channel: <C::Failure as Channel>::NAME,
        payload: object(&CommandError {
            code: refusal.code,
            message: refusal.message,
            details: None,
        }),
        correlation_id,
        job_id,
    }
}

/// `C`'s answer: its result, or its failure.
fn answered<C: Request>(
    done: Result<impl Serialize, Refusal>,
    correlation_id: Option<String>,
    job_id: Option<JobId>,
) -> Reply {
    match done {
        Ok(response) => Reply {
            channel: <C::Result as Channel>::NAME,
            payload: object(&Response { response }),
            correlation_id,
            job_id,
        },
        Err(refusal) => refused::<C>(refusal, correlation_id, job_id),
    }
}

/// An operation's request, decoded; or the refusal of one that is not.
fn request<C: DeserializeOwned>(payload: Value, channel: &str, schema: &str) -> Result<C, Refusal> {
    serde_json::from_value(payload)
        .map_err(|error| Refusal::new(format!("a {channel} that is not a {schema}: {error}")))
}

/// A one-way command, decoded. One that does not decode is dropped.
fn command<C: DeserializeOwned>(payload: Value, channel: &str) -> Option<C> {
    match serde_json::from_value(payload) {
        Ok(command) => Some(command),
        Err(error) => {
            xynolog_logging::warn(
                "A command that does not decode",
                json!({ "component": "handlers", "channel": channel, "error": error.to_string() }),
            );
            None
        }
    }
}

/// Who sent a request of `C`: the gateway stamps every frame it accepts.
fn sender<C: Channel>(user_id: Option<UserId>) -> Result<UserId, Refusal> {
    user_id.ok_or_else(|| Refusal::new(dispatcher_messages_refusals_without_user(C::NAME)))
}

fn unread(error: QueueError) -> Refusal {
    Refusal::coded(error.0, CommandErrorCode::PeerUnavailable)
}

/// What a frame is owed: its reply, where it is a request.
pub type Owed = BoxFuture<'static, Option<Reply>>;

/// A frame that asks for a change, as it came.
struct Came {
    since: Instant,
    trace: Option<TraceCarrier>,
    correlation_id: Option<String>,
}

pub struct Handlers<Q, A> {
    queue: Arc<Q>,
    archivist: Arc<A>,
    line: UnboundedSender<InLine>,
    /// How long after a request that changes a job came it is answered at the
    /// latest.
    answered_within: Duration,
    /// The most bytes a frame sent on the bus may be.
    largest_message: usize,
}

impl<Q: JobQueue, A: Archivist> Handlers<Q, A> {
    pub fn new(
        queue: Arc<Q>,
        archivist: Arc<A>,
        line: UnboundedSender<InLine>,
        answered_within: Duration,
        largest_message: usize,
    ) -> Handlers<Q, A> {
        Handlers {
            queue,
            archivist,
            line,
            answered_within,
            largest_message,
        }
    }

    /// Take a frame of a channel in `COMMANDS`: what changes a job has its
    /// place in the line once this returns. What is returned is the reply it is
    /// owed, once there is one.
    pub fn take_in(self: &Arc<Self>, frame: Frame) -> Owed {
        if frame.bus_frame.channel == JobListRequested::NAME {
            let handlers = self.clone();
            return Box::pin(async move { Some(handlers.list(frame).await) });
        }
        let came = Came {
            since: Instant::now(),
            trace: frame.trace,
            correlation_id: frame.bus_frame.correlation_id,
        };
        let payload = Value::Object(frame.bus_frame.payload);
        match frame.bus_frame.channel.as_str() {
            JobCreate::NAME => self.admitted::<JobCreate>(came, payload),
            JobAsk::NAME => self.admitted::<JobAsk>(came, payload),
            JobTake::NAME => {
                let taking = request::<JobTakeCommand>(payload, JobTake::NAME, "JobTakeCommand");
                self.asked::<JobTake, _>(
                    came,
                    taking.and_then(|command| {
                        let by = sender::<JobTake>(command._user_id.clone())?;
                        let id = command.job_id.clone();
                        Ok((Some(id), |answer| Asked::Take(by, command, answer)))
                    }),
                )
            }
            JobClaim::NAME => {
                let claiming =
                    request::<JobClaimCommand>(payload, JobClaim::NAME, "JobClaimCommand");
                self.asked::<JobClaim, _>(
                    came,
                    claiming.and_then(|command| {
                        let by = sender::<JobClaim>(command._user_id.clone())?;
                        Ok((None, |answer| Asked::Claim(by, command, answer)))
                    }),
                )
            }
            JobSettle::NAME => {
                let ending =
                    request::<JobSettleCommand>(payload, JobSettle::NAME, "JobSettleCommand");
                self.asked::<JobSettle, _>(
                    came,
                    ending.and_then(|command| {
                        let by = sender::<JobSettle>(who(&command))?;
                        let id = crate::decisions::named_by(&command).clone();
                        Ok((Some(id), |answer| {
                            Asked::Settle(by, Box::new(command), answer)
                        }))
                    }),
                )
            }
            JobCancelRequested::NAME => {
                let stopping = request::<JobCancelRequest>(
                    payload,
                    JobCancelRequested::NAME,
                    "JobCancelRequest",
                );
                self.asked::<JobCancelRequested, _>(
                    came,
                    stopping.and_then(|command| {
                        let by = sender::<JobCancelRequested>(command._user_id.clone())?;
                        let id = command.job_id.clone();
                        Ok((Some(id), |answer| Asked::Cancel(by, command, answer)))
                    }),
                )
            }
            JobRegisterWorkers::NAME => {
                let registering = request::<JobRegisterWorkersCommand>(
                    payload,
                    JobRegisterWorkers::NAME,
                    "JobRegisterWorkersCommand",
                );
                self.asked::<JobRegisterWorkers, _>(
                    came,
                    registering.and_then(|command| {
                        let by = sender::<JobRegisterWorkers>(command._user_id.clone())?;
                        Ok((None, |answer| Asked::Register(by, command, answer)))
                    }),
                )
            }
            JobReportProgress::NAME => {
                if let Some(mut command) =
                    command::<JobReportProgressCommand>(payload, JobReportProgress::NAME)
                    && let Some(by) = command._user_id.take()
                {
                    self.enter(came.since, came.trace, Asked::Progress(by, command));
                }
                Box::pin(async { None })
            }
            JobCheckpoint::NAME => {
                if let Some(mut command) =
                    command::<JobCheckpointCommand>(payload, JobCheckpoint::NAME)
                    && let Some(by) = command._user_id.take()
                {
                    self.enter(came.since, came.trace, Asked::Checkpoint(by, command));
                }
                Box::pin(async { None })
            }
            JobStatusRequested::NAME => {
                let handlers = self.clone();
                Box::pin(async move { Some(handlers.status(payload, came.correlation_id).await) })
            }
            JobWorkersRequested::NAME => {
                let handlers = self.clone();
                Box::pin(async move { Some(handlers.workers(came.correlation_id).await) })
            }
            other => {
                xynolog_logging::warn(
                    "A frame on a channel the dispatcher does not answer",
                    json!({ "component": "handlers", "channel": other }),
                );
                Box::pin(async { None })
            }
        }
    }

    /// Take a place in the line. The line ends only with the program.
    fn enter(&self, since: Instant, trace: Option<TraceCarrier>, asked: Asked) {
        let _ = self.line.send(InLine {
            asked,
            since,
            trace,
        });
    }

    /// Take a place in the line for a request of `C`, or refuse it at once; and
    /// the reply it is owed.
    fn asked<C, T>(
        &self,
        came: Came,
        asking: Result<(Option<JobId>, impl FnOnce(Answer<T>) -> Asked), Refusal>,
    ) -> Owed
    where
        C: Request,
        T: Serialize + Send + 'static,
    {
        let Came {
            since,
            trace,
            correlation_id,
        } = came;
        let (job_id, asked) = match asking {
            Ok(asking) => asking,
            Err(refusal) => {
                let refused = refused::<C>(refusal, correlation_id, None);
                return Box::pin(async { Some(refused) });
            }
        };
        let (answer, answers) = oneshot::channel();
        self.enter(since, trace, asked(answer));
        let within = self.answered_within;
        Box::pin(async move {
            let done = in_time(since + within, answers).await;
            Some(answered::<C>(done, correlation_id, job_id))
        })
    }

    /// Admit the job `C` asks for, which waits for the vocabulary aside, and
    /// then takes its place in the line.
    fn admitted<C: Request>(self: &Arc<Self>, came: Came, payload: Value) -> Owed {
        let handlers = self.clone();
        Box::pin(async move {
            let (reads, largest) = (handlers.archivist.as_ref(), handlers.largest_message);
            let record = if C::NAME == JobAsk::NAME {
                admit_asked(payload, reads, largest).await
            } else {
                admit(payload, reads, largest).await
            };
            let done = match record {
                Ok(record) => handlers.held(record, came.trace).await,
                Err(refusal) => Err(refusal),
            };
            if let Err(refusal) = &done {
                xynolog_logging::error(
                    &format!("{} failed", C::NAME),
                    json!({ "component": "handlers", "correlationId": came.correlation_id, "error": refusal.message }),
                );
            }
            Some(answered::<C>(done, came.correlation_id, None))
        })
    }

    /// Have the queue hold a job that was admitted.
    async fn held(&self, record: JobRecord, trace: Option<TraceCarrier>) -> Result<Job, Refusal> {
        let (answer, answers) = oneshot::channel();
        let since = Instant::now();
        self.enter(since, trace, Asked::Create(Box::new(record), answer));
        in_time(since + self.answered_within, answers).await
    }

    async fn status(&self, payload: Value, correlation_id: Option<String>) -> Reply {
        let asked =
            request::<JobStatusRequest>(payload, JobStatusRequested::NAME, "JobStatusRequest");
        let job_id = match asked {
            Ok(request) => request.job_id,
            Err(refusal) => return refused::<JobStatusRequested>(refusal, correlation_id, None),
        };
        let job = match self.queue.read(&job_id).await {
            Ok(Some(read)) => Ok(read.record.job),
            Ok(None) => Err(Refusal::coded(
                dispatcher_messages_refusals_job_not_found(),
                CommandErrorCode::NotFound,
            )),
            Err(error) => Err(unread(error)),
        };
        answered::<JobStatusRequested>(job, correlation_id, Some(job_id))
    }

    /// What each account that said something of its workers said last.
    async fn workers(&self, correlation_id: Option<String>) -> Reply {
        let said = self.queue.workers().await.map_err(unread).map(|records| {
            let mut accounts: Vec<_> = records.into_iter().map(|record| record.said).collect();
            accounts.sort_unstable_by(|a, b| a.account.cmp(&b.account));
            JobWorkersResultResponse { accounts }
        });
        answered::<JobWorkersRequested>(said, correlation_id, None)
    }

    /// One page of the jobs the queue has, in the order they were asked for.
    async fn list(&self, frame: Frame) -> Reply {
        let correlation_id = frame.bus_frame.correlation_id.clone();
        let refused = |refusal| refused::<JobListRequested>(refusal, correlation_id.clone(), None);
        // Read as the SDK reads a frame. A JobListRequest is closed, and the
        // gateway writes who asks on every payload, which is no part of it.
        let request = match heard::<JobListRequested>(Ok(frame))
            .expect("the frame is on job:list-requested")
        {
            Ok(request) => request.payload,
            Err(FrameRefusal { member, reason, .. }) => {
                return refused(Refusal::new(format!(
                    "a job:list-requested that is not a JobListRequest: {}",
                    Fault { member, reason }
                )));
            }
        };
        let page = match self.page(request, correlation_id.as_deref()).await {
            Ok(page) => page,
            Err(error) => {
                xynolog_logging::error(
                    "Failed to list the jobs",
                    json!({ "component": "handlers", "error": error.0 }),
                );
                return refused(unread(error));
            }
        };
        Reply {
            channel: PAGE,
            payload: object(&page),
            correlation_id,
            job_id: None,
        }
    }

    /// The page `request` asks for, with as many jobs as the message that
    /// answers it can carry. The order is read first, of every job, and then
    /// the page's own jobs: so no more than a page of them is ever held.
    async fn page(
        &self,
        request: JobListRequest,
        correlation_id: Option<&str>,
    ) -> Result<JobListResult, QueueError> {
        let JobListRequest {
            resource_id,
            after,
            limit,
        } = request;
        let mut places = self
            .queue
            .jobs(|job| {
                resource_id
                    .as_ref()
                    .is_none_or(|id| *id == params_of(&job).resource_id)
                    .then(|| place_of(&job))
            })
            .await?;
        places.sort_unstable_by(|a, b| in_order(a).cmp(&in_order(b)));
        let empty = |next: Option<JobPosition>| JobListResult {
            response: JobListResponse {
                jobs: Vec::new(),
                total: places.len() as u64,
                limit,
                next,
            },
        };
        let mut at = after.map_or(0, |after| {
            places.partition_point(|place| in_order(place) <= in_order(&after))
        });
        let mut jobs = Vec::new();
        // The jobs' own bytes, each with the comma after it.
        let mut taken = 0;
        while jobs.len() < usize::from(limit)
            && let Some(place) = places.get(at)
        {
            // One the queue has let go of since its place was read is passed
            // over, as one no message can carry is.
            if let Some(job) = self
                .queue
                .read(&place.id)
                .await?
                .map(|read| read.record.job)
            {
                let around = message(PAGE, &empty(Some(place.clone())), correlation_id);
                let room = self.largest_message.saturating_sub(around);
                let bytes = written(&job);
                if bytes <= room {
                    if taken + bytes > room {
                        break;
                    }
                    taken += bytes + 1;
                    jobs.push(job);
                }
            }
            at += 1;
        }
        let mut page = empty((at < places.len()).then(|| places[at - 1].clone()));
        page.response.jobs = jobs;
        Ok(page)
    }
}

/// The channel a page of jobs is answered on.
const PAGE: &str = <<JobListRequested as Request>::Result as Channel>::NAME;

/// What jobs are listed in the order of: when each was asked for, and its id
/// among equals.
fn in_order(place: &JobPosition) -> (&str, &JobId) {
    (&place.created, &place.id)
}

/// Who says what became of an attempt.
fn who(command: &JobSettleCommand) -> Option<UserId> {
    match command {
        JobSettleCommand::CompletedJobSettleCommand(done) => done._user_id.clone(),
        JobSettleCommand::FailedJobSettleCommand(failed) => failed._user_id.clone(),
        JobSettleCommand::ReleasedJobSettleCommand(released) => released._user_id.clone(),
    }
}

/// The line's answer, or that there was none by `latest`. The Archivist is
/// waited for no longer than that, so it is the queue's store that kept it.
async fn in_time<T>(
    latest: Instant,
    answers: oneshot::Receiver<Result<T, Refusal>>,
) -> Result<T, Refusal> {
    match tokio::time::timeout_at(latest, answers).await {
        Ok(Ok(answer)) => answer,
        Ok(Err(_)) | Err(_) => Err(Refusal::coded(
            dispatcher_messages_refusals_no_answer_in_time("queue's store"),
            CommandErrorCode::PeerUnavailable,
        )),
    }
}
