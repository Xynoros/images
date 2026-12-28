//! The job queue the handlers drive, as a contract any broker can keep.
//!
//! A queue holds one record per job (`xynolog::types::JobRecord`), and what
//! each account said last of its workers. It decides nothing: what becomes of
//! a job, and that the log has it first, is `crate::line`'s, which alone
//! writes a job. What a queue must provide, whatever holds it:
//!
//! - **A write over what was read.** A record is written over the one that was
//!   read, and only while that is still the one there: `false` says that
//!   something wrote in between.
//! - **Turns.** It keeps what a job's turn goes by (`crate::turns`) of every
//!   record it reads or writes, and has read them all before it is asked for
//!   the first.
//! - **Redelivery.** A job the dispatcher was holding when it stopped reaches
//!   the next dispatcher, which announces it.
//! - **Announcements.** Everyone is told how a job stands (`job:announce`)
//!   once a change of it is written that is one to tell; when it waited for a
//!   text and does no more; when a dispatcher receives one it has not
//!   announced as it stands; and when it is asked to say one again. What is
//!   not taken is said again. A job that ended is held until its end has been
//!   announced, and that the queue has let go of a job is the last said of it
//!   (`Announcement`).
//! - **Retention.** It lets go of jobs that ended longer ago than it keeps
//!   them (`crate::record::is_kept`), but for one it goes by still
//!   (`crate::turns::Turns::is_gone_by`), and of records that do not decode
//!   once that long has passed since each was written: it announces that, then
//!   deletes the record.
//!
//! What is private to a queue: how it stores and revisions a record, how it
//! delivers and leases a job, what it names things on its broker, and how it
//! schedules its clocks. Nothing here names a broker, and the handlers see
//! nothing else.

use crate::turns::Turns;
use std::fmt;
use std::future::Future;
use tokio::sync::oneshot;
use xynolog::types::{Job, JobAnnouncement, JobId, JobRecord, JobWorkersRecord, UserId};

/// A queue operation that failed: the queue's own message, which a refusal carries.
#[derive(Debug)]
pub struct QueueError(pub String);

impl fmt::Display for QueueError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for QueueError {}

/// How a job stands, for everyone to be told (`job:announce`).
#[derive(Debug)]
pub struct Announcement {
    pub said: JobAnnouncement,
    /// Answered with whether that is done: the gateway took it, or no message
    /// can carry it. One that is not is said again, with the job as it stands
    /// by then.
    pub is_done: oneshot::Sender<bool>,
}

/// A job's record as it was read, and `At`, which only the queue it was read
/// from knows the meaning of: what is there when nothing wrote in between.
#[derive(Debug, Clone)]
pub struct Read<At> {
    pub record: JobRecord,
    pub at: At,
}

/// Whether a change of a job is told to everyone. A checkpoint is not.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Told {
    Everyone,
    Nobody,
}

pub trait JobQueue: Send + Sync + 'static {
    /// What a write needs to know of the record it is to be over.
    type At: Send + Sync;

    /// Store a new job and announce it. Whether it is new: a job the queue has
    /// under its id is left as it is, which is answered without waiting for
    /// anything that is being announced.
    fn create(&self, record: JobRecord) -> impl Future<Output = Result<bool, QueueError>> + Send;

    /// The job's record, if the queue has it: until it has been ended for as
    /// long as the queue keeps one.
    fn read(
        &self,
        id: &JobId,
    ) -> impl Future<Output = Result<Option<Read<Self::At>>, QueueError>> + Send;

    /// Write `record` over the one that was read `at`. Whether it is written:
    /// not where something wrote in between.
    fn write(
        &self,
        at: &Self::At,
        record: JobRecord,
        told: Told,
    ) -> impl Future<Output = Result<bool, QueueError>> + Send;

    /// Announce the job again, as it stands.
    fn say_again(&self, id: &JobId);

    /// Announce that the queue has no such job.
    fn say_gone(&self, id: &JobId);

    /// Read the jobs' turns, as every record read or written so far has them.
    fn turns<T>(&self, read: impl FnOnce(&Turns) -> T) -> T;

    /// Every job the queue has (`read`), in one pass over the records and in
    /// no particular order: each is given to `keep` as it is read, and what
    /// that makes of it is what is held.
    fn jobs<T: Send>(
        &self,
        keep: impl FnMut(Job) -> Option<T> + Send,
    ) -> impl Future<Output = Result<Vec<T>, QueueError>> + Send;

    /// What the account said last of its workers, if anything.
    fn workers_of(
        &self,
        account: &UserId,
    ) -> impl Future<Output = Result<Option<JobWorkersRecord>, QueueError>> + Send;

    /// What each account said last of its workers, in no particular order.
    fn workers(&self) -> impl Future<Output = Result<Vec<JobWorkersRecord>, QueueError>> + Send;

    /// Hold what an account says of its workers, in place of what it said.
    fn set_workers(
        &self,
        record: JobWorkersRecord,
    ) -> impl Future<Output = Result<(), QueueError>> + Send;
}
