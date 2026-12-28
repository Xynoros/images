//! The dispatcher's job queue on NATS JetStream, behind the handlers'
//! `JobQueue` contract. Nothing of the broker leaves this crate.
//!
//! Three primitives, one authority each (protocol/contract/JOBS.md § Storage):
//!
//! - **The key-value bucket** holds the authoritative record of every job
//!   (`JobRecord`). Every write of one is a compare-and-swap on the revision
//!   the broker gives the key.
//! - **A second bucket** holds what each account said last of its workers.
//! - **The work-queue stream** delivers jobs to the dispatcher. A delivered
//!   message is the dispatcher's lease on its job: extended while it lives,
//!   settled once the job has ended and its end is announced, and redelivered
//!   after the acknowledgement window when the dispatcher that held it stops.
//!
//! There is one dispatcher to a knowledge base, so what it has read and written
//! is all there is to know of the jobs. It keeps what their turns go by
//! (`xynolog_dispatcher_handlers::turns`), from every record it reads or
//! writes, and reads them all before it takes its first claim.
//!
//! The layout — stream, subjects, consumer, bucket — is protocol/specs/src/jobs/storage.json's,
//! as the SDK states it (`xynolog::job_storage`).

#![forbid(unsafe_code)]

mod announcing;

use announcing::Announcing;
use async_nats::HeaderMap;
use async_nats::jetstream::context::{PublishError, PublishErrorKind};
use async_nats::jetstream::message::{PublishMessage, StreamMessage};
use async_nats::jetstream::{self, AckKind, consumer::pull, kv, stream};
use bytes::Bytes;
use futures::StreamExt;
use jiff::Timestamp;
use serde_json::json;
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::error::Error;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;
use tokio::sync::mpsc::UnboundedSender;
use tokio::sync::{Notify, oneshot};
use tokio::task::JoinHandle;
use uuid::Uuid;
use xynolog::job_storage::{JOBS_BUCKET, JOBS_CONSUMER, JOBS_STREAM, JOBS_SUBJECT_ROOT};
use xynolog::service_tables::jobs_storage;
use xynolog::types::{Job, JobAnnouncement, JobId, JobRecord, JobType, JobWorkersRecord, UserId};
use xynolog_core::jobs::metadata_of;
use xynolog_core::nats::{self, Voice};
use xynolog_dispatcher_handlers::clock::since;
use xynolog_dispatcher_handlers::queue::{Announcement, JobQueue, QueueError, Read, Told};
use xynolog_dispatcher_handlers::record::{Version, is_kept};
use xynolog_dispatcher_handlers::turns::Turns;

/// The header the broker keeps with a job's record: the ids of the last
/// writes to it, spaces between them and the latest last.
const WRITES: &str = "Xynolog-Writes";

/// How many ids `WRITES` holds. A call whose write went unanswered reads the
/// record again some 5 seconds later: when this many writes have followed by
/// then, its own is taken for one that never arrived.
const WRITES_KEPT: usize = 32;

/// `WRITES` for a write that follows those `earlier` has.
fn with_write(earlier: &str, write: &str) -> String {
    let mut writes: Vec<&str> = earlier.split_whitespace().collect();
    writes.push(write);
    let dropped = writes.len().saturating_sub(WRITES_KEPT);
    writes[dropped..].join(" ")
}

/// Whether the record kept with `headers` has `write` among the last writes
/// to it.
fn has_write(headers: &HeaderMap, write: &str) -> bool {
    headers
        .get(WRITES)
        .is_some_and(|writes| writes.as_str().split_whitespace().any(|id| id == write))
}

/// What a write of a job's record is to be over: the message the broker held,
/// and `WRITES` as that has it.
pub struct At {
    sequence: u64,
    writes: String,
}

impl At {
    fn of(stored: &StreamMessage) -> At {
        At {
            sequence: stored.sequence,
            writes: stored
                .headers
                .get(WRITES)
                .map_or("", |writes| writes.as_str())
                .to_owned(),
        }
    }
}

/// What became of a write to a job's record.
enum Written {
    Stored,
    /// Something wrote in between, so the broker did not store it.
    Overtaken,
    /// The broker did not say: it may have stored it, or may yet.
    Unanswered,
}

/// Whether the broker refused a write because something wrote in between. It
/// has a code of its own for that where the bucket is replicated, which the
/// client does not count as `WrongLastSequence`.
fn overtaken(error: &PublishError) -> bool {
    error.kind() == PublishErrorKind::WrongLastSequence
        || error
            .source()
            .and_then(|source| source.downcast_ref::<jetstream::Error>())
            .is_some_and(|refusal| {
                refusal.error_code() == jetstream::ErrorCode::STREAM_WRONG_LAST_SEQUENCE_CONSTANT
            })
}

/// The broker, and the queue's clocks (the dispatcher's document's `queue` and `timing`).
pub struct Settings {
    pub servers: String,
    pub user: Option<String>,
    pub password: Option<String>,
    pub ack_wait: Duration,
    pub retention: Duration,
    pub retention_sweep: Duration,
}

fn failed(what: &str, error: impl std::fmt::Display) -> QueueError {
    QueueError(format!("{what}: {error}"))
}

/// Refuses a bucket whose keys cannot be read directly, which is how `stored`
/// reads every record. One the dispatcher makes allows it, and one it finds
/// is never changed.
fn readable(bucket: &stream::Config) -> Result<(), QueueError> {
    if bucket.allow_direct {
        return Ok(());
    }
    Err(QueueError(format!(
        "the job bucket allows no direct reads, and the dispatcher reads every record so: \
         set allow_direct on the stream {}",
        bucket.name
    )))
}

/// A stored value as the record it is, or why it is not one.
fn decode(id: &str, stored: &[u8]) -> Result<JobRecord, QueueError> {
    serde_json::from_slice(stored).map_err(|e| failed(&format!("job {id}'s record"), e))
}

/// What a pass over every job makes of one stored value: its record, or
/// nothing for a value that does not decode. That one is reported and passed
/// over, at every pass until retention deletes it (`expired`), and is never
/// given out or listed: were it the pass's failure instead, one bad record
/// would hide every job listed after it.
fn scanned(id: &str, stored: &[u8]) -> Option<JobRecord> {
    match decode(id, stored) {
        Ok(record) => Some(record),
        Err(error) => {
            xynolog_logging::error(
                "A stored job record that does not decode",
                json!({ "component": "job-queue", "jobId": id, "error": error.0 }),
            );
            None
        }
    }
}

/// Whether retention lets go of the value the bucket holds under `id`, last
/// written at `written`: a job the queue keeps no longer. A record that does
/// not decode says neither what state its job is in nor since when, and goes
/// by its last write.
fn expired(id: &str, stored: &[u8], written: Timestamp, retention: Duration) -> bool {
    match scanned(id, stored) {
        Some(record) => !is_kept(&record.job, retention),
        None => since(written) > retention,
    }
}

/// The subject a job of this type is published on.
fn subject(job_type: JobType) -> String {
    format!("{JOBS_SUBJECT_ROOT}.{}", job_type.as_str())
}

/// What an account's workers are kept under: its DID, with its colons, is no
/// key.
fn key_of(account: &UserId) -> String {
    Sha256::digest(account.as_str())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// What an account said of its workers, as it is kept; nothing for a record
/// that does not decode, which is reported, and which what the account says
/// next takes the place of.
fn said_of_workers(key: &str, stored: &[u8]) -> Option<JobWorkersRecord> {
    serde_json::from_slice(stored)
        .inspect_err(|error| {
            xynolog_logging::error(
                "A stored record of an account's workers that does not decode",
                json!({ "component": "job-queue", "key": key, "error": error.to_string() }),
            );
        })
        .ok()
}

/// How the delivery of a job that has ended is settled; nothing for one that
/// has not.
fn settled_by(job: &Job) -> Option<AckKind> {
    match job {
        Job::JobPending(_) | Job::JobRunning(_) => None,
        Job::JobComplete(_) => Some(AckKind::Ack),
        Job::JobFailed(_) | Job::JobCancelled(_) => Some(AckKind::Term),
    }
}

struct Inner {
    client: async_nats::Client,
    context: jetstream::Context,
    kv: kv::Store,
    workers: kv::Store,
    /// The lease of each job whose delivery this dispatcher holds.
    held: Mutex<HashMap<String, jetstream::Message>>,
    turns: Mutex<Turns>,
    announcing: Mutex<Announcing>,
    /// Told when a job gets its turn to be announced.
    turn: Notify,
    /// Held from the reading of a job until the announcement of it is
    /// answered, so that nothing is said of a job after its letting go; and
    /// while a job is made again in place of one that is kept no longer, so
    /// that it is not let go of with that one.
    saying: tokio::sync::Mutex<()>,
    announcements: UnboundedSender<Announcement>,
    settings: Settings,
}

pub struct JetStreamQueue {
    inner: Arc<Inner>,
    tasks: Vec<JoinHandle<()>>,
}

impl Drop for JetStreamQueue {
    fn drop(&mut self) {
        for task in &self.tasks {
            task.abort();
        }
    }
}

impl JetStreamQueue {
    /// Connect to the broker, make the stream, consumer and buckets if they are
    /// missing and the consumer as it is to be if it is not, read every job,
    /// and start taking deliveries and running the clocks. How each job stands
    /// is told on `announcements`, one at a time, each once the one before is
    /// answered.
    pub async fn connect(
        settings: Settings,
        announcements: UnboundedSender<Announcement>,
    ) -> Result<JetStreamQueue, QueueError> {
        let client = nats::connect(
            &settings.servers,
            settings.user.clone(),
            settings.password.clone(),
            Voice {
                tag: "jobs",
                while_down: "queue operations fail until reconnect",
                refused: "the dispatcher",
            },
        )
        .await
        .map_err(|e| QueueError(e.to_string()))?;
        let context = jetstream::new(client.clone());
        let storage = jobs_storage().expect("the SDK holds the table of the queue's layout");
        let kv = bucket(&context, JOBS_BUCKET).await?;
        readable(&kv.stream.cached_info().config)?;
        let workers = bucket(&context, &storage.workers.name).await?;
        let stream = context
            .get_or_create_stream(stream::Config {
                name: JOBS_STREAM.to_owned(),
                subjects: vec![format!("{JOBS_SUBJECT_ROOT}.>")],
                retention: stream::RetentionPolicy::WorkQueue,
                ..Default::default()
            })
            .await
            .map_err(|e| failed("opening the job stream", e))?;
        // Makes it, or makes the one there is this.
        let consumer = stream
            .create_consumer(pull::Config {
                durable_name: Some(JOBS_CONSUMER.to_owned()),
                ack_policy: jetstream::consumer::AckPolicy::Explicit,
                deliver_policy: jetstream::consumer::DeliverPolicy::All,
                ack_wait: settings.ack_wait,
                // Any number of jobs may wait, each on the lease of it.
                max_ack_pending: storage.consumer.max_ack_pending,
                // One retry authority: the retry rule decides; the stream
                // never gives up a message on its own count.
                max_deliver: -1,
                ..Default::default()
            })
            .await
            .map_err(|e| failed("opening the job consumer", e))?;
        let mut messages = consumer
            .messages()
            .await
            .map_err(|e| failed("taking job deliveries", e))?;

        let inner = Arc::new(Inner {
            client,
            context,
            kv,
            workers,
            held: Mutex::default(),
            turns: Mutex::default(),
            announcing: Mutex::default(),
            turn: Notify::new(),
            saying: tokio::sync::Mutex::default(),
            announcements,
            settings,
        });
        for id in inner.keys_in(&inner.kv).await? {
            inner.scan(&id).await?;
        }
        let mut tasks = Vec::new();
        let deliveries = inner.clone();
        tasks.push(tokio::spawn(async move {
            while let Some(message) = messages.next().await {
                match message {
                    Ok(message) => {
                        let inner = deliveries.clone();
                        tokio::spawn(async move { inner.on_delivery(message).await });
                    }
                    Err(error) => xynolog_logging::warn(
                        "Job delivery failed",
                        json!({ "component": "job-queue", "error": error.to_string() }),
                    ),
                }
            }
        }));
        let announcer = inner.clone();
        tasks.push(tokio::spawn(async move {
            loop {
                let next = announcer.announcing().next();
                match next {
                    Some(id) => announcer.announce(&id).await,
                    None => announcer.turn.notified().await,
                }
            }
        }));
        let heartbeat = inner.clone();
        let beat = (heartbeat.settings.ack_wait / 4).max(Duration::from_millis(250));
        tasks.push(tokio::spawn(async move {
            let mut every = tokio::time::interval(beat);
            every.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                every.tick().await;
                heartbeat.look_at_held().await;
            }
        }));
        let retention = inner.clone();
        tasks.push(tokio::spawn(async move {
            let mut every = tokio::time::interval(retention.settings.retention_sweep);
            every.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            every.tick().await;
            loop {
                every.tick().await;
                if let Err(error) = retention.let_go_of_expired_jobs().await {
                    xynolog_logging::warn(
                        "Job retention failed",
                        json!({ "component": "job-queue", "error": error.0 }),
                    );
                }
            }
        }));
        Ok(JetStreamQueue { inner, tasks })
    }
}

/// The bucket of this name, made where the broker has none.
async fn bucket(context: &jetstream::Context, name: &str) -> Result<kv::Store, QueueError> {
    match context.get_key_value(name).await {
        Ok(kv) => Ok(kv),
        Err(_) => context
            .create_key_value(kv::Config {
                bucket: name.to_owned(),
                history: 1,
                ..Default::default()
            })
            .await
            .map_err(|e| failed(&format!("opening the bucket {name}"), e)),
    }
}

impl Inner {
    /// Refuse at once while the broker is away, rather than wait out a
    /// request the client holds until it reconnects.
    fn connected(&self) -> Result<(), QueueError> {
        match self.client.connection_state() {
            async_nats::connection::State::Connected => Ok(()),
            _ => Err(QueueError(format!(
                "the job queue's broker at {} is not connected",
                self.settings.servers
            ))),
        }
    }

    fn held(&self) -> MutexGuard<'_, HashMap<String, jetstream::Message>> {
        self.held.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn turns(&self) -> MutexGuard<'_, Turns> {
        self.turns.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn announcing(&self) -> MutexGuard<'_, Announcing> {
        self.announcing.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// The message the broker holds under `id`: the value, its revision (the
    /// message's sequence), when it was written, and `WRITES`. The client's
    /// own read of a key, `kv::Store::entry`, answers no headers.
    async fn stored(&self, id: &str) -> Result<Option<StreamMessage>, QueueError> {
        self.connected()?;
        let subject = format!("{}{id}", self.kv.prefix);
        match self.kv.stream.direct_get_last_for_subject(subject).await {
            // A deleted key's message has nothing in it, and a record has.
            Ok(message) => Ok(Some(message).filter(|message| !message.payload.is_empty())),
            Err(error) if error.kind() == stream::DirectGetErrorKind::NotFound => Ok(None),
            Err(error) => Err(failed("reading a job", error)),
        }
    }

    /// A named job's record. One that does not decode is the failure.
    async fn read(&self, id: &str) -> Result<Option<Read<At>>, QueueError> {
        let last = self.version_of(id);
        let Some(stored) = self.stored(id).await? else {
            self.forget(id, last.as_ref());
            return Ok(None);
        };
        let record = decode(id, &stored.payload)?;
        self.know(&record.job);
        let at = At::of(&stored);
        Ok(Some(Read { record, at }))
    }

    /// Know how a job stands, and have each announced that waited for it and
    /// does no more.
    fn know(&self, job: &Job) {
        let waited = self.turns().take(job);
        for id in &waited {
            self.say_again(id.as_str());
        }
    }

    /// A named job's record, where the queue has the job still.
    async fn kept(&self, id: &str) -> Result<Option<Read<At>>, QueueError> {
        let read = self.read(id).await?;
        Ok(read.filter(|read| self.keeps(&read.record.job)))
    }

    /// Which record of the job turns go by, where any does.
    fn version_of(&self, id: &str) -> Option<Version> {
        let id = JobId::new(id.to_owned()).ok()?;
        self.turns().version_of(&id)
    }

    /// The queue has no job under `id`, and `last` was its last record that
    /// anything here went by.
    fn forget(&self, id: &str, last: Option<&Version>) {
        if let (Ok(id), Some(last)) = (JobId::new(id.to_owned()), last) {
            self.turns().forget(&id, last);
        }
    }

    /// Whether the queue has the job still: until it has been ended for as
    /// long as jobs are kept, and after that while it is gone by.
    fn keeps(&self, job: &Job) -> bool {
        is_kept(job, self.settings.retention) || self.turns().is_gone_by(&metadata_of(job).id)
    }

    /// One record of a pass over every job. One that does not decode is
    /// reported and passed over (`scanned`).
    async fn scan(&self, id: &str) -> Result<Option<JobRecord>, QueueError> {
        let record = self
            .stored(id)
            .await?
            .and_then(|stored| scanned(id, &stored.payload));
        if let Some(record) = &record {
            self.know(&record.job);
        }
        Ok(record)
    }

    fn encode(record: &JobRecord) -> Bytes {
        Bytes::from(serde_json::to_vec(record).expect("a job record serializes"))
    }

    /// Write a job's record over the one there is `at`, or its first where that
    /// is none, unless something wrote in between. The write goes under an id
    /// of its own, `write`.
    async fn put(
        &self,
        id: &str,
        record: &JobRecord,
        at: Option<&At>,
        write: &str,
    ) -> Result<Written, QueueError> {
        let earlier = at.map_or("", |at| at.writes.as_str());
        let message = PublishMessage::build()
            .payload(Self::encode(record))
            .header(WRITES, with_write(earlier, write).as_str())
            .expected_last_subject_sequence(at.map_or(0, |at| at.sequence));
        let subject = format!("{}{id}", self.kv.prefix);
        let answered = match self.context.send_publish(subject, message).await {
            Ok(sent) => sent.await,
            Err(error) => Err(error),
        };
        match answered {
            Ok(_) => Ok(Written::Stored),
            Err(error) if overtaken(&error) => Ok(Written::Overtaken),
            Err(error)
                if matches!(
                    error.kind(),
                    PublishErrorKind::TimedOut | PublishErrorKind::BrokenPipe
                ) =>
            {
                xynolog_logging::warn(
                    "The broker did not answer a write to a job's record",
                    json!({ "component": "job-queue", "jobId": id, "error": error.to_string() }),
                );
                Ok(Written::Unanswered)
            }
            Err(error) => Err(failed("writing a job's record", error)),
        }
    }

    /// Write a job's record as `put` does: whether it is written.
    ///
    /// The broker can store a write and its word of that be late or lost. Such
    /// a write is known by its id when the record is read again, though others
    /// have followed it. A broker that is still away then cannot be asked: the
    /// call fails, and its write may be stored all the same. So the job is
    /// announced, as it stands once the broker can be asked, though nothing of
    /// it may have changed.
    async fn written(
        &self,
        id: &str,
        record: &JobRecord,
        at: Option<&At>,
        told: Told,
    ) -> Result<bool, QueueError> {
        let write = Uuid::new_v4().simple().to_string();
        let version = Version::of(&record.job);
        let is_written = match self.put(id, record, at, &write).await? {
            Written::Stored => true,
            Written::Overtaken => false,
            Written::Unanswered => {
                if told == Told::Everyone {
                    self.changed(id, version.clone());
                }
                let stored = self.stored(id).await?;
                stored.is_some_and(|stored| has_write(&stored.headers, &write))
            }
        };
        if is_written {
            self.know(&record.job);
            if told == Told::Everyone {
                self.changed(id, version);
            }
        }
        Ok(is_written)
    }

    /// Have a job announced in its turn, which is written as `version`.
    fn changed(&self, id: &str, version: Version) {
        self.announcing().changed(id, version);
        self.turn.notify_one();
    }

    /// Have a job announced in its turn, though nothing of it changed.
    fn say_again(&self, id: &str) {
        self.announcing().again(id);
        self.turn.notify_one();
    }

    /// Announce a job as it stands. When it has ended and that is taken, its
    /// lease is settled. What is not taken, or cannot be read, has its turn
    /// again when the job's lease is next looked at.
    async fn announce(&self, id: &str) {
        let _saying = self.saying.lock().await;
        let last = self.announcing().version_of(id);
        let job = match self.read(id).await {
            Ok(Some(read)) => read.record.job,
            Ok(None) => return self.announce_gone(id, last.as_ref()).await,
            Err(error) => {
                return xynolog_logging::warn(
                    "A job to announce could not be read",
                    json!({ "component": "job-queue", "jobId": id, "error": error.0 }),
                );
            }
        };
        // What is said of one the queue keeps no longer is retention's to say.
        if !self.keeps(&job) {
            return;
        }
        let version = Version::of(&job);
        let settled = settled_by(&job);
        let said = JobAnnouncement {
            job: Some(job.clone()),
            ..JobAnnouncement::new(metadata_of(&job).id.clone())
        };
        if !self.tell(said).await {
            return;
        }
        self.announcing().said(id, version);
        if let Some(how) = settled {
            self.settle(id, how).await;
        }
    }

    /// Announce that the queue has no such job, where a request named it. Of
    /// one that retention let go of, that was said. `last` is what was known of
    /// it before it was found to be gone.
    async fn announce_gone(&self, id: &str, last: Option<&Version>) {
        let named = self.announcing().is_gone(id);
        if let Some(id) = named
            .then(|| JobId::new(id.to_owned()))
            .and_then(Result::ok)
            && !self.tell(JobAnnouncement::new(id)).await
        {
            return;
        }
        self.announcing().forget(id, last);
    }

    /// Have the dispatcher tell everyone, and answer whether that is done.
    async fn tell(&self, said: JobAnnouncement) -> bool {
        let (is_done, answer) = oneshot::channel();
        self.announcements
            .send(Announcement { said, is_done })
            .is_ok()
            && answer.await.unwrap_or(false)
    }

    /// Every key in a bucket, each once and in no order, gathered before any
    /// is read: the subjects of the bucket's stream. The client asks for them
    /// until an answer holds none, up to 100,000 at a time, and a key made
    /// between two answers can have the second repeat one of the first, hence a
    /// set. `kv::Store::keys` walks the records, so one written meanwhile can
    /// come twice or not at all. It also leaves the broker a consumer for 30
    /// seconds each time, and a stream has 1,000 at most by default: a client
    /// that lists the jobs often would stop every pass here.
    async fn keys_in(&self, bucket: &kv::Store) -> Result<HashSet<String>, QueueError> {
        self.connected()?;
        let prefix = &bucket.prefix;
        let mut subjects = bucket
            .stream
            .info_with_subjects(format!("{prefix}>"))
            .await
            .map_err(|e| failed("listing jobs", e))?;
        let mut all = HashSet::new();
        while let Some(subject) = subjects.next().await {
            let (subject, _) = subject.map_err(|e| failed("listing jobs", e))?;
            let key = subject
                .strip_prefix(prefix)
                .expect("the broker answers only subjects under the prefix asked for");
            all.insert(key.to_owned());
        }
        Ok(all)
    }

    /// A delivery: held, and announced unless this dispatcher has announced
    /// the job as it stands. One whose job has ended is held until its end is
    /// announced. One the queue has no record of is terminated.
    async fn on_delivery(&self, message: jetstream::Message) {
        let id = serde_json::from_slice::<serde_json::Value>(&message.payload)
            .ok()
            .and_then(|v| v["jobId"].as_str().map(str::to_owned));
        let Some(id) = id else {
            let _ = message.ack_with(AckKind::Term).await;
            return;
        };
        let read = match self.read(&id).await {
            Ok(read) => read,
            Err(error) => {
                xynolog_logging::warn(
                    "Job delivery handling failed",
                    json!({ "component": "job-queue", "error": error.0 }),
                );
                return;
            }
        };
        let Some(Read { record, .. }) = read else {
            let _ = message.ack_with(AckKind::Term).await;
            return;
        };
        self.held().insert(id.clone(), message);
        self.announcing().delivered(&id, Version::of(&record.job));
        self.turn.notify_one();
    }

    /// Conclude this dispatcher's lease on a job, if it holds one.
    async fn settle(&self, id: &str, how: AckKind) {
        let held = self.held().remove(id);
        if let Some(held) = held {
            let _ = held.ack_with(how).await;
        }
    }

    /// Settle each lease whose job has ended and had its end announced, and
    /// extend every other, giving a job whose last announcement was not taken
    /// its turn again.
    async fn look_at_held(&self) {
        self.announcing().again_of_those_gone();
        let ids: Vec<String> = self.held().keys().cloned().collect();
        for id in ids {
            let Ok(read) = self.read(&id).await else {
                continue;
            };
            let Some(Read { record, .. }) = read else {
                self.settle(&id, AckKind::Term).await;
                continue;
            };
            let job = record.job;
            let settled = settled_by(&job);
            let is_settled = self
                .announcing()
                .looked_at(&id, Version::of(&job), settled.is_some());
            self.turn.notify_one();
            if let Some(how) = settled.filter(|_| is_settled) {
                self.settle(&id, how).await;
                continue;
            }
            let message = self.held().get(&id).cloned();
            if let Some(message) = message {
                let _ = message.ack_with(AckKind::Progress).await;
            }
        }
    }

    /// Retention: let go of every record that has `expired`, but for a job that
    /// is gone by still. That is announced,
    /// and the record then deleted, leaving no marker on the bucket (a purge
    /// of the bucket's own stream, by subject). The pass ends at the first
    /// announcement that is not taken, and what is left is the next one's.
    async fn let_go_of_expired_jobs(&self) -> Result<(), QueueError> {
        let retention = self.settings.retention;
        let mut deleted = 0;
        let bucket = self
            .context
            .get_stream(format!("KV_{JOBS_BUCKET}"))
            .await
            .map_err(|e| failed("opening the job bucket's stream", e))?;
        for id in self.keys_in(&self.kv).await? {
            let _saying = self.saying.lock().await;
            let Some(stored) = self.stored(&id).await? else {
                continue;
            };
            let written = Timestamp::from_nanosecond(stored.time.unix_timestamp_nanos())
                .map_err(|e| failed("reading when a job was last written", e))?;
            // What is stored under no job's id is no job anybody was told of.
            let job_id = JobId::new(id.clone()).ok();
            let is_gone_by = |id: &JobId| self.turns().is_gone_by(id);
            if !expired(&id, &stored.payload, written, retention)
                || job_id.as_ref().is_some_and(is_gone_by)
            {
                continue;
            }
            if let Some(job_id) = job_id
                && !self.tell(JobAnnouncement::new(job_id)).await
            {
                break;
            }
            // Once the record is deleted, a job can be made again under its id
            // and delivered: this one's lease is settled before, and only what
            // is known of this one is forgotten after.
            self.settle(&id, AckKind::Term).await;
            bucket
                .purge()
                .filter(format!("$KV.{JOBS_BUCKET}.{id}"))
                .await
                .map_err(|e| failed("deleting an expired job", e))?;
            let last = decode(&id, &stored.payload)
                .ok()
                .map(|record| Version::of(&record.job));
            self.announcing().forget(&id, last.as_ref());
            self.forget(&id, last.as_ref());
            deleted += 1;
        }
        if deleted > 0 {
            xynolog_logging::info(
                "Jobs let go of",
                json!({ "component": "job-queue", "deletedCount": deleted }),
            );
        }
        Ok(())
    }

    /// What the account kept under `key` said last of its workers.
    async fn workers_under(&self, key: &str) -> Result<Option<JobWorkersRecord>, QueueError> {
        self.connected()?;
        let kept = self
            .workers
            .get(key)
            .await
            .map_err(|e| failed("reading what an account says of its workers", e))?;
        Ok(kept.and_then(|kept| said_of_workers(key, &kept)))
    }

    async fn publish(&self, job_type: JobType, id: &str) -> Result<(), QueueError> {
        self.connected()?;
        let payload = Bytes::from(
            serde_json::to_vec(&json!({ "jobId": id })).expect("a delivery serializes"),
        );
        self.context
            .publish(subject(job_type), payload)
            .await
            .map_err(|e| failed("publishing a job", e))?
            .await
            .map_err(|e| failed("publishing a job", e))?;
        Ok(())
    }
}

impl JobQueue for JetStreamQueue {
    type At = At;

    async fn create(&self, record: JobRecord) -> Result<bool, QueueError> {
        let inner = &self.inner;
        inner.connected()?;
        let (id, job_type) = {
            let metadata = metadata_of(&record.job);
            (metadata.id.clone(), metadata.r#type)
        };
        let id = id.as_str();
        if !inner.written(id, &record, None, Told::Everyone).await? {
            // Whoever asks again for one that is there does not wait for what is
            // being announced.
            if inner.kept(id).await?.is_some() {
                return Ok(false);
            }
            // One the queue keeps no longer is not there, whether or not its
            // record is: it may be let go of at this moment.
            let _saying = inner.saying.lock().await;
            let over = inner.read(id).await?;
            if over
                .as_ref()
                .is_some_and(|over| inner.keeps(&over.record.job))
            {
                return Ok(false);
            }
            let at = over.as_ref().map(|over| &over.at);
            if !inner.written(id, &record, at, Told::Everyone).await? {
                return Ok(false);
            }
        }
        inner.publish(job_type, id).await?;
        Ok(true)
    }

    async fn read(&self, id: &JobId) -> Result<Option<Read<At>>, QueueError> {
        self.inner.kept(id.as_str()).await
    }

    async fn write(&self, at: &At, record: JobRecord, told: Told) -> Result<bool, QueueError> {
        let id = metadata_of(&record.job).id.clone();
        self.inner
            .written(id.as_str(), &record, Some(at), told)
            .await
    }

    fn say_again(&self, id: &JobId) {
        self.inner.say_again(id.as_str());
    }

    fn say_gone(&self, id: &JobId) {
        self.inner.announcing().gone(id.as_str());
        self.inner.turn.notify_one();
    }

    fn turns<T>(&self, read: impl FnOnce(&Turns) -> T) -> T {
        read(&self.inner.turns())
    }

    async fn jobs<T: Send>(
        &self,
        mut keep: impl FnMut(Job) -> Option<T> + Send,
    ) -> Result<Vec<T>, QueueError> {
        let mut kept = Vec::new();
        for id in self.inner.keys_in(&self.inner.kv).await? {
            if let Some(record) = self.inner.scan(&id).await?
                && self.inner.keeps(&record.job)
            {
                kept.extend(keep(record.job));
            }
        }
        Ok(kept)
    }

    async fn workers_of(&self, account: &UserId) -> Result<Option<JobWorkersRecord>, QueueError> {
        self.inner.workers_under(&key_of(account)).await
    }

    async fn workers(&self) -> Result<Vec<JobWorkersRecord>, QueueError> {
        let mut said = Vec::new();
        for key in self.inner.keys_in(&self.inner.workers).await? {
            said.extend(self.inner.workers_under(&key).await?);
        }
        Ok(said)
    }

    async fn set_workers(&self, record: JobWorkersRecord) -> Result<(), QueueError> {
        self.inner.connected()?;
        let kept = serde_json::to_vec(&record).expect("a record of workers serializes");
        self.inner
            .workers
            .put(key_of(&record.said.account), kept.into())
            .await
            .map_err(|e| failed("writing what an account says of its workers", e))?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stored(job_id: &str, resource_id: &str) -> Vec<u8> {
        serde_json::to_vec(&json!({
            "job": {
                "status": "pending",
                "metadata": {
                    "id": job_id,
                    "type": "mark",
                    "userId": "did:web:example.org:users:alice",
                    "created": "2026-10-02T00:00:00.000Z",
                    "revision": 1,
                    "retryCount": 0,
                    "maxRetries": 1,
                },
                "params": { "resourceId": resource_id, "motivation": "highlighting" },
            },
            "events": 0,
        }))
        .expect("JSON")
    }

    #[test]
    fn a_bucket_that_allows_no_direct_reads_is_refused_and_what_to_set_is_named() {
        let bucket = |allow_direct| stream::Config {
            name: "KV_jobs".to_owned(),
            allow_direct,
            ..Default::default()
        };
        assert!(readable(&bucket(true)).is_ok());
        let refusal = readable(&bucket(false)).expect_err("a refusal").0;
        assert!(
            refusal.ends_with("set allow_direct on the stream KV_jobs"),
            "{refusal}"
        );
    }

    #[test]
    fn a_pass_over_every_job_goes_on_past_a_record_that_does_not_decode() {
        let bucket = [
            ("job-1", stored("job-1", "r1")),
            ("job-2", stored("job-2", "..")),
            ("job-3", b"not a record".to_vec()),
            ("job-4", stored("job-4", "r4")),
        ];
        let passed: Vec<String> = bucket
            .iter()
            .filter_map(|(id, stored)| scanned(id, stored))
            .map(|record| metadata_of(&record.job).id.to_string())
            .collect();
        assert_eq!(passed, ["job-1", "job-4"]);
    }

    /// A tagging job's record as the bucket holds it: its resource and its
    /// schema beside the parameters it was created with, in whatever order
    /// they were written. It reads as a job with that schema, and written
    /// again it says what it said.
    #[test]
    fn a_stored_tagging_jobs_record_reads_with_its_schema_and_is_written_as_it_was_read() {
        let schema = json!({
            "id": "irac", "name": "IRAC", "description": "Issue, rule, application, conclusion",
            "domain": "legal",
            "tags": [{ "name": "Issue", "description": "The question", "examples": ["Whether"] }],
        });
        let sent = json!({
            "motivation": "tagging", "schemaId": "irac", "categories": ["Issue"], "language": "en",
        });
        let mut params = sent.clone();
        params["schema"] = schema.clone();
        params["resourceId"] = json!("r1");
        let stored = json!({
            "job": {
                "status": "pending",
                "metadata": {
                    "id": "job-1",
                    "type": "mark",
                    "userId": "did:web:example.org:users:alice",
                    "created": "2026-10-02T00:00:00.000Z",
                    "revision": 1,
                    "retryCount": 0,
                    "maxRetries": 1,
                },
                "params": params,
            },
            "events": 0,
        });

        let record = decode("job-1", &serde_json::to_vec(&stored).expect("JSON"))
            .expect("the record decodes");
        let Job::JobPending(job) = &record.job else {
            panic!("a pending job decoded as another state");
        };
        assert_eq!(job.params.resource_id, "r1");
        assert_eq!(
            job.params.schema,
            Some(serde_json::from_value(schema).expect("a tag schema"))
        );
        assert_eq!(serde_json::Value::Object(job.params.rest.clone()), sent);

        // Nothing is added, dropped or rewritten: only the order of a job's
        // parameters is the writer's.
        let written = serde_json::to_vec(&record).expect("a record serializes");
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&written).expect("JSON"),
            stored
        );
        // And what it writes it reads back the same, to the byte.
        let again = decode("job-1", &written).expect("it decodes again");
        assert_eq!(
            serde_json::to_vec(&again).expect("a record serializes"),
            written
        );
    }

    /// What retention deletes: a job that ended longer ago than its window,
    /// or at no time that can be read, and a record that does not decode once
    /// it was last written that long ago. An open job stays, however old.
    #[test]
    fn retention_deletes_what_ended_and_what_does_not_decode_once_that_is_long_enough_ago() {
        let window = Duration::from_secs(60 * 60);
        let ago = |hours| Timestamp::now() - jiff::SignedDuration::from_hours(hours);
        let (recent, old) = (ago(0), ago(2));
        let ended = |status: &str, completed_at: &str| {
            let mut record: serde_json::Value =
                serde_json::from_slice(&stored("job-1", "r1")).expect("JSON");
            let job = &mut record["job"];
            job["status"] = json!(status);
            let holder = "did:web:example.org:users:bob";
            job["attempt"] = json!(1);
            job["holder"] = json!(holder);
            job["startedAt"] = json!("2026-10-02T00:00:00.000Z");
            job["completedAt"] = json!(completed_at);
            job["progress"] = json!({});
            match status {
                "failed" => job["error"] = json!("it broke"),
                "cancelled" => {
                    job["cancelRequested"] =
                        json!({ "by": holder, "at": "2026-10-02T00:00:00.000Z" });
                }
                _ => {}
            }
            serde_json::to_vec(&record).expect("JSON")
        };
        let deleted = |stored: &[u8], written| expired("job-1", stored, written, window);

        for status in ["complete", "failed", "cancelled"] {
            // Whenever it was written: a job's own record says when it ended.
            for written in [recent, old] {
                assert!(
                    !deleted(&ended(status, &recent.to_string()), written),
                    "{status}"
                );
                assert!(
                    deleted(&ended(status, &old.to_string()), written),
                    "{status}"
                );
                assert!(deleted(&ended(status, "a while ago"), written), "{status}");
            }
        }
        assert!(!deleted(&stored("job-1", "r1"), old));
        for undecodable in [&b"not a record"[..], &stored("job-1", "..")] {
            assert!(!deleted(undecodable, recent));
            assert!(deleted(undecodable, old));
        }
    }

    #[test]
    fn a_record_is_kept_with_the_last_writes_to_it_the_latest_last() {
        let writes: Vec<String> = (0..=WRITES_KEPT).map(|n| format!("write-{n}")).collect();
        let kept = writes
            .iter()
            .fold(String::new(), |earlier, write| with_write(&earlier, write));
        assert_eq!(kept, writes[1..].join(" "));

        let mut headers = HeaderMap::new();
        assert!(!has_write(&headers, &writes[1]));
        headers.insert(WRITES, kept.as_str());
        assert!(!has_write(&headers, &writes[0]));
        assert!(writes[1..].iter().all(|write| has_write(&headers, write)));
        assert!(!has_write(&headers, "write"));
    }

    #[test]
    fn a_conflict_is_known_by_either_of_the_brokers_codes_and_no_other_refusal_is_one() {
        let refused = |kind: PublishErrorKind, code: u64| {
            let refusal: jetstream::Error =
                serde_json::from_value(json!({ "code": 400, "err_code": code })).expect("an error");
            overtaken(&PublishError::with_source(kind, refusal))
        };
        assert!(refused(PublishErrorKind::WrongLastSequence, 10071));
        assert!(refused(PublishErrorKind::Other, 10164));
        assert!(!refused(PublishErrorKind::Other, 10077));
        assert!(!overtaken(&PublishError::new(PublishErrorKind::TimedOut)));
    }

    #[test]
    fn a_named_jobs_record_that_does_not_decode_is_the_failure_and_says_which() {
        let error = decode("job-2", &stored("job-2", "..")).expect_err("`..` is no ResourceId");
        assert!(error.0.starts_with("job job-2's record: "), "{}", error.0);
    }
}
