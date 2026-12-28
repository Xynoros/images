//! The line everything that changes a job stands in: each request is taken
//! once the one before it is answered, in the order they came, so none decides
//! by what another is changing (JOBS.md § Channels). Nothing else writes a
//! job.
//!
//! What becomes of a job is in the log of its resource before it is so in the
//! queue (JOBS.md § The record comes first): so whoever asks for a change waits
//! for the Archivist, and with them whoever stands behind.

use crate::archivist::{Archivist, Unrecorded};
use crate::checkpoint::Checkpoint;
use crate::clock::now;
use crate::decisions::{self, Step, Stood, Unfit};
use crate::log::Heard;
use crate::message::written;
use crate::progress::{Report, Reports};
use crate::queue::{JobQueue, QueueError, Read, Told};
use crate::record::metadata_mut;
use crate::refusal::Refusal;
use crate::transitions as becomes;
use crate::turns::{Candidate, Holding};
use serde_json::json;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::mpsc::UnboundedReceiver;
use tokio::sync::oneshot;
use tokio::time::Instant;
use xynolog::service_texts::{
    dispatcher_messages_refusals_job_not_found, dispatcher_messages_refusals_job_too_large,
    dispatcher_messages_refusals_no_answer_in_time, dispatcher_messages_refusals_none_pending,
    dispatcher_messages_refusals_not_registered, dispatcher_messages_refusals_result_of_another,
};
use xynolog::types::{
    CommandErrorCode, Job, JobAppendCommand, JobAppendEvent, JobAttempt, JobCancelRequest,
    JobCheckpointCommand, JobClaimCommand, JobClaimReply, JobError, JobHeld, JobId, JobMade,
    JobRecord, JobRegisterWorkersCommand, JobRegisterWorkersResultResponse, JobReply,
    JobReportProgressCommand, JobRunning, JobSettleCommand, JobTakeCommand, JobTakeReply,
    JobWorkersOfAccount, JobWorkersRecord, TraceCarrier, UserId,
};
use xynolog_core::jobs::{ended_at, metadata_of, params_of};

/// How often a change is decided again, because the log or the queue had
/// something else, before something is taken to be wrong.
const ROUNDS: usize = 20;

/// Where a request's answer goes.
pub type Answer<T> = oneshot::Sender<Result<T, Refusal>>;

/// What stands in the line.
pub enum Asked {
    /// A job that was admitted, to be held.
    Create(Box<JobRecord>, Answer<Job>),
    Take(UserId, JobTakeCommand, Answer<JobTakeReply>),
    Claim(UserId, JobClaimCommand, Answer<JobClaimReply>),
    Settle(UserId, Box<JobSettleCommand>, Answer<JobReply>),
    Cancel(UserId, JobCancelRequest, Answer<JobReply>),
    Register(
        UserId,
        JobRegisterWorkersCommand,
        Answer<JobRegisterWorkersResultResponse>,
    ),
    Progress(UserId, JobReportProgressCommand),
    Checkpoint(UserId, JobCheckpointCommand),
}

/// One request in the line.
pub struct InLine {
    pub asked: Asked,
    /// When it came.
    pub since: Instant,
    /// The trace it came in, which what is done for it belongs to.
    pub trace: Option<TraceCarrier>,
}

/// The line's times.
#[derive(Debug, Clone, Copy)]
pub struct Times {
    /// How long after a request came the Archivist is waited for.
    pub waited_for: Duration,
    /// How long passes between two records of a job's progress.
    pub progress_every: Duration,
}

/// How a job stands once what was asked of it is settled.
struct Standing {
    accepted: bool,
    record: JobRecord,
}

pub struct Line<Q, A> {
    queue: Arc<Q>,
    archivist: Arc<A>,
    waited_for: Duration,
    /// When the Archivist was last waited for in vain. Whoever had come by then
    /// has waited with whoever that was.
    in_vain: Option<Instant>,
    /// The jobs whose assignment could not be recorded, each with the moment.
    postponed: HashMap<JobId, String>,
    /// Those of them that are not read since. The queue may have the
    /// assignment, and have failed to say so.
    unread: HashSet<JobId>,
    reports: Reports,
}

fn unstored(error: QueueError) -> Refusal {
    Refusal::coded(error.0, CommandErrorCode::PeerUnavailable)
}

fn not_found() -> Refusal {
    Refusal::coded(
        dispatcher_messages_refusals_job_not_found(),
        CommandErrorCode::NotFound,
    )
}

fn unrecorded(why: Unrecorded) -> Refusal {
    let words = match why {
        Unrecorded::NoSuchResource(words) | Unrecorded::Refused(words) => words,
        Unrecorded::NoAnswer => dispatcher_messages_refusals_no_answer_in_time("Archivist"),
    };
    Refusal::coded(words, CommandErrorCode::PeerUnavailable)
}

/// Until `due`, or for ever where nothing is.
async fn until(due: Option<Instant>) {
    match due {
        Some(due) => tokio::time::sleep_until(due).await,
        None => std::future::pending().await,
    }
}

impl<Q: JobQueue, A: Archivist> Line<Q, A> {
    pub fn new(queue: Arc<Q>, archivist: Arc<A>, times: Times) -> Line<Q, A> {
        Line {
            queue,
            archivist,
            waited_for: times.waited_for,
            in_vain: None,
            postponed: HashMap::new(),
            unread: HashSet::new(),
            reports: Reports::new(times.progress_every),
        }
    }

    /// Take each request as its turn comes, and record each report of progress
    /// as it falls due, until no more can come.
    pub async fn run(mut self, mut asked: UnboundedReceiver<InLine>) {
        loop {
            tokio::select! {
                next = asked.recv() => match next {
                    Some(InLine { asked, since, trace }) => {
                        xynolog::trace::continuing(trace.as_ref(), self.take(asked, since)).await;
                    }
                    None => return,
                },
                () = until(self.reports.next_due()) => {
                    for (id, report) in self.reports.all_due() {
                        self.record_progress(&id, report).await;
                    }
                }
            }
        }
    }

    /// Do what is asked, and answer. One whose asker has been refused by now,
    /// because its turn did not come in time, is passed over: they ask again.
    async fn take(&mut self, asked: Asked, since: Instant) {
        match asked {
            Asked::Create(record, answer) if !answer.is_closed() => {
                let _ = answer.send(self.create(*record).await);
            }
            Asked::Take(by, command, answer) if !answer.is_closed() => {
                let _ = answer.send(self.take_one(&by, &command, since).await);
            }
            Asked::Claim(by, command, answer) if !answer.is_closed() => {
                let _ = answer.send(self.claim(&by, &command, since).await);
            }
            Asked::Settle(by, command, answer) if !answer.is_closed() => {
                let _ = answer.send(self.settle(&by, &command, since).await);
            }
            Asked::Cancel(by, request, answer) if !answer.is_closed() => {
                let _ = answer.send(self.cancel(&by, &request, since).await);
            }
            Asked::Register(by, command, answer) if !answer.is_closed() => {
                let _ = answer.send(self.register(by, command).await);
            }
            Asked::Progress(by, command) => self.report(by, command).await,
            Asked::Checkpoint(by, command) => self.checkpoint(&by, command).await,
            Asked::Create(..)
            | Asked::Take(..)
            | Asked::Claim(..)
            | Asked::Settle(..)
            | Asked::Cancel(..)
            | Asked::Register(..) => {}
        }
    }

    /// Hold a job, unless the queue has it: the job, as it stands.
    async fn create(&mut self, record: JobRecord) -> Result<Job, Refusal> {
        let metadata = metadata_of(&record.job).clone();
        if self.queue.create(record.clone()).await.map_err(unstored)? {
            xynolog_logging::info(
                "Job created",
                json!({ "component": "line", "jobId": metadata.id, "jobType": metadata.r#type.as_str(), "rule": metadata.rule }),
            );
            return Ok(record.job);
        }
        let held = self.queue.read(&metadata.id).await.map_err(unstored)?;
        let Some(Read { record: held, .. }) = held else {
            return Err(unstored(QueueError(format!(
                "job {} is held, and cannot be read",
                metadata.id
            ))));
        };
        self.say_again_if_it_waits(&held.job);
        Ok(held.job)
    }

    async fn take_one(
        &mut self,
        by: &UserId,
        command: &JobTakeCommand,
        since: Instant,
    ) -> Result<JobTakeReply, Refusal> {
        let taken =
            |stood: &Stood| decisions::taken(stood, by, command.last_attempt, &command.instrument);
        let Standing { accepted, record } = self.named(&command.job_id, since, taken).await?;
        let theirs = accepted.then_some((record.context, record.made));
        let (context, made) = theirs.unwrap_or_default();
        Ok(JobTakeReply {
            context,
            made,
            ..JobTakeReply::new(accepted, record.job)
        })
    }

    async fn claim(
        &mut self,
        by: &UserId,
        command: &JobClaimCommand,
        since: Instant,
    ) -> Result<JobClaimReply, Refusal> {
        let (worker, instrument) = (&command.worker, &command.instrument);
        let registered = self.queue.workers_of(by).await.map_err(unstored)?;
        let Some(registered) = registered
            .into_iter()
            .flat_map(|registered| registered.said.workers)
            .find(|one| one.id.as_ref() == Some(worker))
        else {
            return Err(Refusal::coded(
                dispatcher_messages_refusals_not_registered(),
                CommandErrorCode::NotRegistered,
            ));
        };

        let held = self.held_by_workers_of(by).await?;
        for held in held.into_iter().filter(|held| held.worker == *worker) {
            let has = |stood: &Stood| decisions::given_again(stood, by, worker);
            if let Some(reply) = given(self.settle_on(&held.job_id, since, has).await?) {
                return Ok(reply);
            }
        }

        let mut passed = HashSet::new();
        loop {
            let mut waiting = self
                .queue
                .turns(|turns| turns.in_order(by, &registered.accepts));
            waiting.retain(|candidate| !passed.contains(&candidate.id));
            let Some(id) = self.first_of(&waiting) else {
                return Err(Refusal::coded(
                    dispatcher_messages_refusals_none_pending(),
                    CommandErrorCode::NonePending,
                ));
            };
            if self.has_waited(since) {
                return Err(unrecorded(Unrecorded::NoAnswer));
            }
            let assigned = |stood: &Stood| decisions::claimed(stood, by, worker, instrument);
            match self.settle_on(&id, since, assigned).await {
                Ok(standing) => match given(standing) {
                    Some(reply) => return Ok(reply),
                    None => {
                        passed.insert(id);
                    }
                },
                Err(refusal) => {
                    self.unread.insert(id.clone());
                    self.postponed.insert(id, now());
                    return Err(refusal);
                }
            }
        }
    }

    /// Every job that one of the account's workers claimed and has. Who has a
    /// job is known by what was read of it, so those that are not read since an
    /// assignment of them failed are read first.
    async fn held_by_workers_of(&mut self, account: &UserId) -> Result<Vec<JobHeld>, Refusal> {
        for id in self.unread.clone() {
            self.queue.read(&id).await.map_err(unstored)?;
            self.unread.remove(&id);
        }
        Ok(self.queue.turns(|turns| turns.held_by_workers_of(account)))
    }

    /// The first of the jobs whose turn it is. One that could not be recorded
    /// is passed over while a job waits that was asked for before that; of
    /// several that are not, the one that failed first is tried first.
    fn first_of(&self, waiting: &[Candidate]) -> Option<JobId> {
        let earliest = waiting
            .iter()
            .filter(|candidate| !self.postponed.contains_key(&candidate.id))
            .map(|candidate| &candidate.created)
            .min();
        let mut in_turn = waiting.iter().filter(|candidate| {
            self.postponed
                .get(&candidate.id)
                .is_none_or(|failed| earliest.is_none_or(|created| created >= failed))
        });
        let first = in_turn.next()?;
        let Some(failed) = self.postponed.get(&first.id) else {
            return Some(first.id.clone());
        };
        let sooner = in_turn
            .filter_map(|candidate| Some((self.postponed.get(&candidate.id)?, candidate)))
            .min_by(|(a, _), (b, _)| a.cmp(b))
            .filter(|(other, _)| *other < failed);
        Some(sooner.map_or(first, |(_, candidate)| candidate).id.clone())
    }

    async fn settle(
        &mut self,
        by: &UserId,
        command: &JobSettleCommand,
        since: Instant,
    ) -> Result<JobReply, Refusal> {
        let id = decisions::named_by(command);
        let attempt = decisions::attempt_of(command);
        let progress = self.reports.of(id, by, attempt).cloned();
        let ended = |stood: &Stood| decisions::settled(stood, by, command, progress.as_ref());
        self.named(id, since, ended).await.map(replied)
    }

    async fn cancel(
        &mut self,
        by: &UserId,
        request: &JobCancelRequest,
        since: Instant,
    ) -> Result<JobReply, Refusal> {
        let stopped = |stood: &Stood| decisions::stopped(stood, by, &request.instrument);
        self.named(&request.job_id, since, stopped)
            .await
            .map(replied)
    }

    /// What an account says of its workers, in place of what it said, unless
    /// this is a copy that comes late.
    async fn register(
        &mut self,
        account: UserId,
        command: JobRegisterWorkersCommand,
    ) -> Result<JobRegisterWorkersResultResponse, Refusal> {
        let held = self.held_by_workers_of(&account).await?;
        let last = self.queue.workers_of(&account).await.map_err(unstored)?;
        let is_late =
            last.is_some_and(|last| last.client == command.client && last.number > command.number);
        if !is_late {
            let record = JobWorkersRecord {
                said: JobWorkersOfAccount {
                    account: account.clone(),
                    registered_at: now(),
                    workers: command.workers,
                },
                client: command.client,
                number: command.number,
            };
            self.queue.set_workers(record).await.map_err(unstored)?;
        }
        Ok(JobRegisterWorkersResultResponse { held })
    }

    /// Who has the job, where that is `by`, in this attempt at it.
    fn open_attempt(&self, id: &JobId, by: &UserId, attempt: JobAttempt) -> Option<Holding> {
        self.queue.turns(|turns| {
            turns
                .holding(id)
                .filter(|held| held.holder == *by && held.attempt == attempt)
                .cloned()
        })
    }

    async fn report(&mut self, by: UserId, command: JobReportProgressCommand) {
        let JobReportProgressCommand {
            job_id,
            attempt,
            progress,
            ..
        } = command;
        let Some(held) = self.open_attempt(&job_id, &by, attempt) else {
            return;
        };
        let bytes = written(&progress);
        if bytes > held.room_for_progress {
            return xynolog_logging::warn(
                "A report larger than its job has room for was not recorded",
                json!({ "component": "line", "jobId": job_id, "bytes": bytes, "room": held.room_for_progress }),
            );
        }
        let report = Report {
            holder: by,
            attempt,
            progress,
        };
        if let Some(report) = self.reports.take(&job_id, report) {
            self.record_progress(&job_id, report).await;
        }
    }

    async fn record_progress(&mut self, id: &JobId, report: Report) {
        let Report {
            holder,
            attempt,
            progress,
        } = report;
        let recorded = self
            .change_the_open(id, &holder, attempt, Told::Everyone, |job| {
                becomes::progressed(job, &progress)
            })
            .await;
        match recorded {
            Ok(true) => self.reports.recorded(id),
            Ok(false) => {}
            Err(error) => xynolog_logging::error(
                "Progress was not recorded",
                json!({ "component": "line", "jobId": id, "error": error.0 }),
            ),
        }
    }

    async fn checkpoint(&mut self, by: &UserId, command: JobCheckpointCommand) {
        let id = &command.job_id;
        if self.open_attempt(id, by, command.attempt).is_none() {
            return;
        }
        let checkpoint = Checkpoint {
            completed_units: command.completed_units,
            unit_cursors: command.unit_cursors,
        };
        let recorded = self
            .change_the_open(id, by, command.attempt, Told::Nobody, |job| {
                becomes::checkpointed(job, &checkpoint)
            })
            .await;
        if let Err(error) = recorded {
            xynolog_logging::error(
                "A checkpoint was not recorded",
                json!({ "component": "line", "jobId": id, "error": error.0 }),
            );
        }
    }

    /// Change what the queue alone says of a job, while this attempt at it is
    /// open: whether it was.
    async fn change_the_open(
        &mut self,
        id: &JobId,
        holder: &UserId,
        attempt: JobAttempt,
        told: Told,
        change: impl Fn(&JobRunning) -> JobRunning,
    ) -> Result<bool, QueueError> {
        for _ in 0..ROUNDS {
            let Some(read) = self.queue.read(id).await? else {
                return Ok(false);
            };
            let job = match &read.record.job {
                Job::JobRunning(job) if job.holder == *holder && job.attempt == attempt => job,
                _ => return Ok(false),
            };
            let changed = change(job);
            let (events, made) = (read.record.events, &read.record.made);
            if self
                .write(&read, changed.into(), events, made.clone(), told)
                .await?
                .is_some()
            {
                return Ok(true);
            }
        }
        Err(exhausted(id))
    }

    /// Whether the Archivist was waited for in vain since this came, or may be
    /// waited for no longer.
    fn has_waited(&self, since: Instant) -> bool {
        self.in_vain.is_some_and(|ended| since <= ended) || since.elapsed() >= self.waited_for
    }

    /// Have the Archivist append what becomes of a job, or say how it stands.
    async fn heard(
        &mut self,
        command: &JobAppendCommand,
        since: Instant,
    ) -> Result<Heard, Unrecorded> {
        if self.has_waited(since) {
            return Err(Unrecorded::NoAnswer);
        }
        let within = self.waited_for.saturating_sub(since.elapsed());
        let answer = self.archivist.append(command, within).await;
        if answer == Err(Unrecorded::NoAnswer) {
            self.in_vain = Some(Instant::now());
        }
        Heard::read(answer?).map_err(|error| {
            Unrecorded::Refused(format!("an event of job {}: {error}", command.job_id))
        })
    }

    /// Settle what is asked of the job a request names, as `decide` has it. The
    /// queue having no such job is the refusal, and everyone is told so.
    async fn named(
        &mut self,
        id: &JobId,
        since: Instant,
        decide: impl Fn(&Stood) -> Step,
    ) -> Result<Standing, Refusal> {
        match self.settle_on(id, since, decide).await? {
            Some(standing) => {
                if standing.accepted {
                    self.say_again_if_it_waits(&standing.record.job);
                }
                Ok(standing)
            }
            None => {
                self.queue.say_gone(id);
                Err(not_found())
            }
        }
    }

    /// A request that finds a job waiting has it announced again.
    fn say_again_if_it_waits(&self, job: &Job) {
        if matches!(job, Job::JobPending(_)) {
            self.queue.say_again(&metadata_of(job).id);
        }
    }

    /// Decide what becomes of a job until the queue and the log say the same of
    /// it, and answer how it stands; nothing for a job the queue does not have.
    async fn settle_on(
        &mut self,
        id: &JobId,
        since: Instant,
        decide: impl Fn(&Stood) -> Step,
    ) -> Result<Option<Standing>, Refusal> {
        // What the log said that is not to be written: an attempt that the
        // queue does not have, or that something was made.
        let mut heard: Option<Heard> = None;
        for _ in 0..ROUNDS {
            let Some(read) = self.queue.read(id).await.map_err(unstored)? else {
                return Ok(None);
            };
            let (after, made) = match &heard {
                Some(heard) => (heard.count, heard.made.clone()),
                None => (read.record.events, read.record.made.clone()),
            };
            let stood = Stood {
                job: read.record.job.clone(),
                made: made.clone(),
                log: heard.clone(),
            };
            let standing = |accepted, record: JobRecord, made: Option<JobMade>| {
                Ok(Some(Standing {
                    accepted,
                    record: JobRecord { made, ..record },
                }))
            };
            let mut is_so = false;
            let becoming = match decide(&stood) {
                Step::Answer { accepted } => return standing(accepted, read.record, made),
                Step::Refuse(unfit) => {
                    return Err(Refusal::new(match unfit {
                        Unfit::OfAnother => dispatcher_messages_refusals_result_of_another(),
                        Unfit::TooLarge => dispatcher_messages_refusals_job_too_large(),
                    }));
                }
                Step::IfItStands => {
                    is_so = true;
                    None
                }
                Step::ByTheLog => None,
                Step::Becomes(becoming) => Some(*becoming),
            };
            let event: Option<JobAppendEvent> =
                becoming.as_ref().map(|becoming| becoming.event.clone());
            let command = JobAppendCommand {
                event,
                ..JobAppendCommand::new(
                    params_of(&read.record.job).resource_id.clone(),
                    id.clone(),
                    after,
                )
            };
            let said = match self.heard(&command, since).await {
                Ok(said) => said,
                // What is over stays as it ended.
                Err(Unrecorded::NoSuchResource(_)) if ended_at(&read.record.job).is_some() => {
                    return standing(false, read.record, made);
                }
                Err(Unrecorded::NoSuchResource(words)) => {
                    let failed = becomes::without_a_resource(&read.record.job, JobError(words));
                    self.write(&read, failed.into(), after, made, Told::Everyone)
                        .await
                        .map_err(unstored)?;
                    heard = None;
                    continue;
                }
                Err(why) => return Err(unrecorded(why)),
            };
            if let Some(becoming) = becoming
                && said.has(&becoming.event, after)
            {
                let job = becomes::with_made(becoming.job, said.made.clone());
                let written = self
                    .write(&read, job, said.count, said.made.clone(), Told::Everyone)
                    .await
                    .map_err(unstored)?;
                match written {
                    Some(record) => return standing(true, record, said.made),
                    None => heard = None,
                }
                continue;
            }
            match said.learned(&read.record.job) {
                Some(job) => {
                    self.write(&read, job, said.count, said.made.clone(), Told::Everyone)
                        .await
                        .map_err(unstored)?;
                    heard = None;
                }
                None if is_so => {
                    return standing(true, read.record, said.made);
                }
                None => heard = Some(said),
            }
        }
        Err(unstored(exhausted(id)))
    }

    /// Write how a job stands over the record that was read of it: the record
    /// as it is then, or nothing where something wrote in between.
    async fn write(
        &mut self,
        read: &Read<Q::At>,
        mut job: Job,
        events: u64,
        made: Option<JobMade>,
        told: Told,
    ) -> Result<Option<JobRecord>, QueueError> {
        metadata_mut(&mut job).revision = metadata_of(&read.record.job).revision + 1;
        let record = JobRecord {
            context: read.record.context.clone(),
            made,
            ..JobRecord::new(job, events)
        };
        if !self.queue.write(&read.at, record.clone(), told).await? {
            return Ok(None);
        }
        let id = &metadata_of(&record.job).id;
        if !matches!(record.job, Job::JobRunning(_)) {
            self.reports.over(id);
        }
        if !matches!(record.job, Job::JobPending(_)) {
            self.postponed.remove(id);
        }
        Ok(Some(record))
    }
}

fn exhausted(id: &JobId) -> QueueError {
    QueueError(format!(
        "Job {id} transition failed after {ROUNDS} CAS attempts"
    ))
}

fn replied(standing: Standing) -> JobReply {
    JobReply {
        accepted: standing.accepted,
        job: standing.record.job,
    }
}

/// What a claim answers of a job the worker has; nothing for any other.
fn given(standing: Option<Standing>) -> Option<JobClaimReply> {
    match standing {
        Some(Standing {
            accepted: true,
            record:
                JobRecord {
                    job: Job::JobRunning(job),
                    context,
                    ..
                },
        }) => Some(JobClaimReply {
            context,
            ..JobClaimReply::new(job)
        }),
        Some(_) | None => None,
    }
}
