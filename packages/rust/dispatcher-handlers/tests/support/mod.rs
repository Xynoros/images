//! What the handlers' tests share: a job queue held in memory, an Archivist
//! that keeps the log of each job, and the dispatcher's handlers over the two.
//! Each of the two can be told to fail as the real one can.

#![allow(dead_code, reason = "each test takes what it needs of this")]

use serde_json::{Map, Value, json};
use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;
use tokio::sync::mpsc::unbounded_channel;
use xynolog::testing::as_id;
use xynolog::transport::Frame;
use xynolog::types::{
    BusFrame, Job, JobAppendCommand, JobAppendEvent, JobAppendOkResponse, JobId, JobMade,
    JobRecord, JobWorkersRecord, TagSchema, UserId,
};
use xynolog_core::jobs::metadata_of;
use xynolog_dispatcher_handlers::archivist::{Archivist, Unrecorded};
use xynolog_dispatcher_handlers::handlers::{Handlers, Reply};
use xynolog_dispatcher_handlers::line::{Line, Times};
use xynolog_dispatcher_handlers::queue::{JobQueue, QueueError, Read, Told};
use xynolog_dispatcher_handlers::record::{Version, metadata_mut};
use xynolog_dispatcher_handlers::refusal::Refusal;
use xynolog_dispatcher_handlers::turns::Turns;

/// The most bytes a frame the handlers answer with may be.
pub const LARGEST_MESSAGE: usize = 1 << 20;
/// How long after a request came the Archivist is waited for.
pub const WAITED_FOR: Duration = Duration::from_secs(8);
/// How long after a request came it is answered at the latest.
pub const ANSWERED_WITHIN: Duration = Duration::from_secs(9);
/// How long passes between two records of a job's progress.
pub const PROGRESS_EVERY: Duration = Duration::from_secs(5);

pub const ALICE: &str = "did:web:example.org:users:alice";
pub const BOB: &str = "did:web:example.org:users:bob";
pub const CAROL: &str = "did:web:example.org:users:carol";

fn locked<T>(held: &Mutex<T>) -> MutexGuard<'_, T> {
    held.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

// ── The queue ─────────────────────────────────────────────────────────────

/// What a queue announced.
#[derive(Debug, Clone, PartialEq)]
pub enum Said {
    /// The job's status, and its revision.
    Stands(JobId, &'static str, u64),
    /// That the queue has no such job.
    Gone(JobId),
}

#[derive(Default)]
struct Held {
    records: HashMap<JobId, (u64, JobRecord)>,
    turns: Turns,
    workers: HashMap<UserId, JobWorkersRecord>,
    said: Vec<Said>,
    /// What it says in place of doing anything.
    is_away: Option<&'static str>,
    /// It is away from the write after this many.
    away_after: Option<usize>,
    /// How many of the next writes something else is quicker than.
    overtaken: usize,
    /// What it makes of the next write, which it stores.
    word_of_the_next: Word,
}

/// What a queue says of a write that it stores.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Word {
    #[default]
    Stored,
    /// That it is not there, which it was not when that was looked at.
    NotThere,
    /// None: the broker is away by then.
    Lost,
}

/// A queue that keeps its jobs as long as it lives.
#[derive(Default)]
pub struct InMemory(Mutex<Held>);

/// How a job stands, in a word.
pub fn status(job: &Job) -> &'static str {
    match job {
        Job::JobPending(_) => "pending",
        Job::JobRunning(_) => "running",
        Job::JobComplete(_) => "complete",
        Job::JobFailed(_) => "failed",
        Job::JobCancelled(_) => "cancelled",
    }
}

impl Held {
    fn there(&self) -> Result<(), QueueError> {
        match self.is_away {
            Some(why) => Err(QueueError(why.to_owned())),
            None => Ok(()),
        }
    }

    fn write(&mut self, record: JobRecord, told: Told) {
        let metadata = metadata_of(&record.job);
        let (id, revision) = (metadata.id.clone(), metadata.revision);
        let waited = self.turns.take(&record.job);
        if told == Told::Everyone {
            let stands = status(&record.job);
            self.said.push(Said::Stands(id.clone(), stands, revision));
        }
        for id in waited {
            self.say(&id);
        }
        let sequence = self
            .records
            .get(&id)
            .map_or(1, |(sequence, _)| sequence + 1);
        self.records.insert(id, (sequence, record));
    }

    fn say(&mut self, id: &JobId) {
        let (_, record) = &self.records[id];
        let revision = metadata_of(&record.job).revision;
        self.said
            .push(Said::Stands(id.clone(), status(&record.job), revision));
    }
}

impl InMemory {
    /// It is away, and says `why`; or it is back.
    pub fn is_away(&self, why: Option<&'static str>) {
        locked(&self.0).is_away = why;
    }

    /// It takes this many writes more, and is away then.
    pub fn is_away_after(&self, writes: usize) {
        locked(&self.0).away_after = Some(writes);
    }

    /// Something else writes to the job before each of the next `times`.
    pub fn overtaken(&self, times: usize) {
        locked(&self.0).overtaken = times;
    }

    /// It stores the next write, and says this of it.
    pub fn says_of_the_next(&self, word: Word) {
        locked(&self.0).word_of_the_next = word;
    }

    pub fn has(&self, record: JobRecord) {
        locked(&self.0).write(record, Told::Nobody);
    }

    /// It has the job no longer.
    pub fn lets_go_of(&self, id: &str) {
        let mut held = locked(&self.0);
        let id = as_id::<JobId>(id);
        let (_, record) = held.records.remove(&id).expect("it has the job");
        held.turns.forget(&id, &Version::of(&record.job));
    }

    pub fn record(&self, id: &str) -> JobRecord {
        locked(&self.0).records[&as_id::<JobId>(id)].1.clone()
    }

    pub fn is_empty(&self) -> bool {
        locked(&self.0).records.is_empty()
    }

    /// What it announced since this was last asked.
    pub fn said(&self) -> Vec<Said> {
        std::mem::take(&mut locked(&self.0).said)
    }
}

impl JobQueue for InMemory {
    type At = u64;

    async fn create(&self, record: JobRecord) -> Result<bool, QueueError> {
        let mut held = locked(&self.0);
        held.there()?;
        let is_new = !held.records.contains_key(&metadata_of(&record.job).id);
        if is_new {
            held.write(record, Told::Everyone);
        }
        Ok(is_new)
    }

    async fn read(&self, id: &JobId) -> Result<Option<Read<u64>>, QueueError> {
        let mut held = locked(&self.0);
        held.there()?;
        let Some((at, record)) = held.records.get(id).cloned() else {
            return Ok(None);
        };
        for id in held.turns.take(&record.job) {
            held.say(&id);
        }
        Ok(Some(Read { record, at }))
    }

    async fn write(&self, at: &u64, record: JobRecord, told: Told) -> Result<bool, QueueError> {
        let mut held = locked(&self.0);
        match &mut held.away_after {
            Some(0) => {
                held.away_after = None;
                held.is_away = Some("the broker is away");
            }
            Some(writes) => *writes -= 1,
            None => {}
        }
        held.there()?;
        let id = metadata_of(&record.job).id.clone();
        if held.overtaken > 0 {
            held.overtaken -= 1;
            held.records.get_mut(&id).expect("it was read").0 += 1;
        }
        if held.records[&id].0 != *at {
            return Ok(false);
        }
        let word = std::mem::take(&mut held.word_of_the_next);
        if word != Word::Stored {
            held.records.insert(id, (at + 1, record));
        } else {
            held.write(record, told);
        }
        match word {
            Word::Stored => Ok(true),
            Word::NotThere => Ok(false),
            Word::Lost => Err(QueueError("the broker is away".to_owned())),
        }
    }

    fn say_again(&self, id: &JobId) {
        locked(&self.0).say(id);
    }

    fn say_gone(&self, id: &JobId) {
        locked(&self.0).said.push(Said::Gone(id.clone()));
    }

    fn turns<T>(&self, read: impl FnOnce(&Turns) -> T) -> T {
        read(&locked(&self.0).turns)
    }

    async fn jobs<T: Send>(
        &self,
        keep: impl FnMut(Job) -> Option<T> + Send,
    ) -> Result<Vec<T>, QueueError> {
        let held = locked(&self.0);
        held.there()?;
        let jobs = held.records.values().map(|(_, record)| record.job.clone());
        Ok(jobs.filter_map(keep).collect())
    }

    async fn workers_of(&self, account: &UserId) -> Result<Option<JobWorkersRecord>, QueueError> {
        let held = locked(&self.0);
        held.there()?;
        Ok(held.workers.get(account).cloned())
    }

    async fn workers(&self) -> Result<Vec<JobWorkersRecord>, QueueError> {
        let held = locked(&self.0);
        held.there()?;
        Ok(held.workers.values().cloned().collect())
    }

    async fn set_workers(&self, record: JobWorkersRecord) -> Result<(), QueueError> {
        let mut held = locked(&self.0);
        held.there()?;
        held.workers.insert(record.said.account.clone(), record);
        Ok(())
    }
}

// ── The Archivist ─────────────────────────────────────────────────────────

/// How the Archivist answers a `job:append`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Manner {
    /// As it should.
    Answers,
    /// Not at all, and it has written nothing.
    Silent,
    /// Not at all, though it has written what it was sent.
    SilentOnceWritten,
    Refuses(&'static str),
    /// It holds no such resource.
    HoldsNone,
}

/// What the log has of one job.
#[derive(Debug, Clone, Default)]
struct Log {
    events: Vec<JobAppendEvent>,
    made: Option<JobMade>,
}

struct Kept {
    manner: Manner,
    logs: HashMap<JobId, Log>,
}

/// An Archivist that keeps the log of each job. It registers no vocabulary.
pub struct Records(Mutex<Kept>);

impl Records {
    fn new() -> Records {
        Records(Mutex::new(Kept {
            manner: Manner::Answers,
            logs: HashMap::new(),
        }))
    }

    pub fn is(&self, manner: Manner) {
        locked(&self.0).manner = manner;
    }

    /// The types of the events the log has of a job, the earliest first.
    pub fn log_of(&self, id: &str) -> Vec<String> {
        let kept = locked(&self.0);
        let events = kept.logs.get(&as_id::<JobId>(id)).map(|log| &log.events);
        let of_type = |event: &JobAppendEvent| {
            let event = json!(event);
            event["type"].as_str().expect("its type").to_owned()
        };
        events.into_iter().flatten().map(of_type).collect()
    }

    /// Something was made for a job.
    pub fn has_made(&self, id: &str, made: Value) {
        let made = serde_json::from_value(made).expect("what was made");
        let mut kept = locked(&self.0);
        kept.logs.entry(as_id(id)).or_default().made = Some(made);
    }

    fn append(&self, command: &JobAppendCommand) -> JobAppendOkResponse {
        let mut kept = locked(&self.0);
        let log = kept.logs.entry(command.job_id.clone()).or_default();
        if let Some(event) = &command.event
            && command.after == log.events.len() as u64
        {
            log.events.push(event.clone());
        }
        let is_first =
            |event: &JobAppendEvent| matches!(event, JobAppendEvent::AssignedJobAppend(_));
        let from = log.events.iter().rposition(is_first).unwrap_or(0);
        let stored = log.events[from..].iter().zip(1..).map(|(event, number)| {
            let event = json!(event);
            serde_json::from_value(json!({
                "id": format!("event-{number}"),
                "type": event["type"],
                "timestamp": "2026-10-02T00:00:00.000Z",
                "userId": ALICE,
                "version": 1,
                "payload": event["payload"],
                "metadata": { "sequenceNumber": number },
            }))
            .expect("a stored event")
        });
        JobAppendOkResponse {
            made: log.made.clone(),
            ..JobAppendOkResponse::new(log.events.len() as u64, stored.collect())
        }
    }
}

impl Archivist for Records {
    async fn entity_types(&self) -> Result<Vec<String>, Refusal> {
        Ok(Vec::new())
    }

    async fn tag_schemas(&self) -> Result<Vec<TagSchema>, Refusal> {
        Ok(Vec::new())
    }

    async fn append(
        &self,
        command: &JobAppendCommand,
        within: Duration,
    ) -> Result<JobAppendOkResponse, Unrecorded> {
        let manner = locked(&self.0).manner;
        match manner {
            Manner::Answers => return Ok(Records::append(self, command)),
            Manner::Refuses(why) => return Err(Unrecorded::Refused(why.to_owned())),
            Manner::HoldsNone => {
                return Err(Unrecorded::NoSuchResource("Resource not found".to_owned()));
            }
            Manner::SilentOnceWritten => drop(Records::append(self, command)),
            Manner::Silent => {}
        }
        tokio::time::sleep(within).await;
        Err(Unrecorded::NoAnswer)
    }
}

// ── The dispatcher over them ──────────────────────────────────────────────

/// A frame of `payload` on `channel`, as the bus delivers a request.
pub fn frame(channel: &str, payload: Value) -> Frame {
    let Value::Object(payload) = payload else {
        panic!("a payload is an object");
    };
    Frame {
        bus_frame: BusFrame {
            channel: channel.to_owned(),
            correlation_id: Some("c1".to_owned()),
            payload,
            scope: None,
        },
        trace: None,
        stream_id: None,
    }
}

/// What came of a request: what it answers, or its failure.
pub type Outcome = Result<Value, Map<String, Value>>;

pub fn outcome(reply: Option<Reply>) -> Outcome {
    let mut reply = reply.expect("a request is answered");
    match reply.payload.remove("response") {
        Some(response) => Ok(response),
        None => Err(reply.payload),
    }
}

/// A failure of `message`, with `code` where it has one.
pub fn failure(message: &str, code: Option<&str>) -> Outcome {
    let mut failure = json!({ "message": message });
    if let Some(code) = code {
        failure["code"] = json!(code);
    }
    let Value::Object(failure) = failure else {
        unreachable!("it is an object")
    };
    Err(failure)
}

/// The dispatcher's handlers and the line behind them, over a queue and an
/// Archivist of a test's own.
pub struct World {
    pub queue: Arc<InMemory>,
    pub records: Arc<Records>,
    pub handlers: Arc<Handlers<InMemory, Records>>,
}

impl World {
    pub fn new() -> World {
        World::carrying(LARGEST_MESSAGE)
    }

    /// One whose messages may be `largest` bytes.
    pub fn carrying(largest: usize) -> World {
        let (queue, records) = (Arc::new(InMemory::default()), Arc::new(Records::new()));
        let (in_line, asked) = unbounded_channel();
        let times = Times {
            waited_for: WAITED_FOR,
            progress_every: PROGRESS_EVERY,
        };
        tokio::spawn(Line::new(queue.clone(), records.clone(), times).run(asked));
        let handlers = Arc::new(Handlers::new(
            queue.clone(),
            records.clone(),
            in_line,
            ANSWERED_WITHIN,
            largest,
        ));
        World {
            queue,
            records,
            handlers,
        }
    }

    /// Send a request as `by`. It has its place in the line when this returns.
    pub fn sends(
        &self,
        by: &str,
        channel: &str,
        mut payload: Value,
    ) -> impl Future<Output = Outcome> + use<> {
        payload["_userId"] = json!(by);
        let owed = self.handlers.take_in(frame(channel, payload));
        async move { outcome(owed.await) }
    }

    /// Send a command, and have it dealt with.
    pub async fn tells(&self, by: &str, channel: &str, mut payload: Value) {
        payload["_userId"] = json!(by);
        assert!(
            self.handlers
                .take_in(frame(channel, payload))
                .await
                .is_none(),
            "a command is answered"
        );
        // What stands before this in the line is done when it is answered.
        let _ = self
            .sends(by, "job:cancel-requested", json!({ "jobId": "job-none" }))
            .await;
        locked(&self.queue.0)
            .said
            .retain(|said| *said != Said::Gone(as_id("job-none")));
    }

    /// Have Alice ask for a `mark` job on `resource_id`: its id.
    pub async fn created(&self, resource_id: &str) -> String {
        let job = self
            .sends(
                ALICE,
                "job:create",
                json!({ "key": format!("for-{resource_id}"), "job": {
                    "jobType": "mark", "resourceId": resource_id,
                    "params": { "motivation": "highlighting" },
                } }),
            )
            .await
            .expect("the job is admitted");
        job["metadata"]["id"].as_str().expect("its id").to_owned()
    }

    /// Have Alice ask for one, which is as old as that.
    pub async fn created_at(&self, resource_id: &str, created: &str) -> String {
        let id = self.created(resource_id).await;
        let mut record = self.queue.record(&id);
        let metadata = metadata_mut(&mut record.job);
        metadata.created = created.to_owned();
        self.queue.lets_go_of(&id);
        self.queue.has(record);
        id
    }

    /// Take a job by its id.
    pub fn takes(
        &self,
        by: &str,
        id: &str,
        last_attempt: u64,
    ) -> impl Future<Output = Outcome> + use<> {
        self.sends(
            by,
            "job:take",
            json!({ "jobId": id, "lastAttempt": last_attempt }),
        )
    }

    /// End an attempt at a job.
    pub fn ends(
        &self,
        by: &str,
        id: &str,
        attempt: u64,
        outcome: &str,
    ) -> impl Future<Output = Outcome> + use<> {
        let mut end = json!({ "jobId": id, "attempt": attempt, "outcome": outcome });
        if outcome == "failed" {
            end["error"] = json!("it broke");
        }
        self.sends(by, "job:settle", end)
    }

    /// Have `by` register one worker, `one`, that highlights.
    pub async fn registered(&self, by: &str) {
        self.sends(
            by,
            "job:register-workers",
            json!({ "client": "a-client", "number": 1, "workers": [{
                "id": "one",
                "accepts": [{ "jobType": "mark", "params": { "motivation": "highlighting" } }],
            }] }),
        )
        .await
        .expect("it is registered");
    }

    pub fn claims(&self, by: &str) -> impl Future<Output = Outcome> + use<> {
        self.sends(by, "job:claim", json!({ "worker": "one" }))
    }
}
