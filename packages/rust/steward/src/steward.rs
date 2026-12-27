//! The Steward at work: it hears of the record and of the queue on a stream
//! of its own, reads what it is to look at, and asks for what is lacking
//! (STEWARD.md). It reaches both by the bus alone.
//!
//! Two things go on at once: hearing, which only notes what is to be looked
//! at (`crate::known`), and looking, one resource after another, so that each
//! ask is answered before the next is sent.

use crate::job_id::job_id;
use crate::jobs::{AsksFor, End, HeldJob, Until, content_of};
use crate::known::{Found, Known, Next, fields};
use crate::look::{Does, Made, Stands, Told, What, does};
use crate::rules::{Content, Facts, Rule, Rules, Unread, job_for};
use futures::StreamExt;
use futures::future::{self, Either, try_join_all};
use jiff::Timestamp;
use serde::de::DeserializeOwned;
use serde_json::{Map, Value, json};
use std::collections::{HashMap, HashSet};
use std::pin::pin;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;
use tokio::sync::{Notify, watch};
use tokio::time::MissedTickBehavior;
use xynolog::bus::{Bus, StreamError, reply_channels_for};
use xynolog::channels::{
    BrowseEventsRequested, BrowseResourceRequested, BrowseResourcesRequested, Channel, JobAnnounce,
    JobAsk, JobAssigned, JobCancelled, JobCompleted, JobFailed, JobListRequested, Request,
    YieldCloned, YieldCreated,
};
use xynolog::errors::{BusRequestErrorCode, RequestFailure};
use xynolog::read_as;
use xynolog::retry::{FOLLOW, RetryFacts};
use xynolog::service_tables::steward_followed;
use xynolog::timing::ClientTiming;
use xynolog::transport::Transport;
use xynolog::types::{
    Agent, AttributedEvent, BrowseEventsRequest, BrowseResourceRequest, BrowseResourcesRequest,
    ConnectionState, JobAskCommand, JobId, JobListRequest, JobResult, JobRule,
    ResourceClonedPayload, ResourceCreatedPayload, ResourceId, StoredEventResponse, UserId,
};

/// How many resources, and how many jobs, one page of a list is asked for.
const RESOURCES_PER_PAGE: u64 = 200;
const JOBS_PER_PAGE: u16 = 200;

/// The channels the Steward's stream names: what it hears, and the replies it
/// awaits.
pub fn channels() -> Vec<String> {
    let replies = reply_channels_for(&[
        BrowseResourcesRequested::NAME,
        BrowseResourceRequested::NAME,
        BrowseEventsRequested::NAME,
        JobListRequested::NAME,
        JobAsk::NAME,
    ]);
    followed()
        .into_iter()
        .chain([JobAnnounce::NAME.to_owned()])
        .chain(replies.into_iter().map(str::to_owned))
        .collect()
}

/// The events that have it look at a resource.
fn followed() -> Vec<String> {
    steward_followed()
        .expect("the SDK holds the table of what the Steward follows")
        .events
}

/// What is said of a resource that lacks something, by the name the gauge
/// `xynolog.steward.resources` gives it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Waits,
    Later,
    GivesUp,
    Unread,
}

impl Outcome {
    pub const ALL: [Outcome; 4] = [
        Outcome::Waits,
        Outcome::Later,
        Outcome::GivesUp,
        Outcome::Unread,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Outcome::Waits => "waits",
            Outcome::Later => "later",
            Outcome::GivesUp => "gives-up",
            Outcome::Unread => "unread",
        }
    }

    fn of(found: &Found) -> Outcome {
        match found {
            Found::Waits => Outcome::Waits,
            Found::Later => Outcome::Later,
            Found::GivesUp(_) => Outcome::GivesUp,
            Found::Unread => Outcome::Unread,
        }
    }
}

/// A read that failed, which was logged.
struct Failed;

/// Why a read failed: nobody answered as it asks, or nothing can be made of
/// the answer.
struct Why {
    said: String,
    /// Whether it may be answered soon, as the SDK's `follow` rule has it.
    may_pass: bool,
}

impl From<RequestFailure> for Why {
    fn from(failure: RequestFailure) -> Why {
        Why {
            said: failure.to_string(),
            may_pass: FOLLOW.retryable(&RetryFacts {
                code: Some(failure.code()),
                ..RetryFacts::default()
            }),
        }
    }
}

impl From<String> for Why {
    fn from(said: String) -> Why {
        Why {
            said,
            may_pass: false,
        }
    }
}

/// What a resource's first event says of it.
struct First {
    creator: UserId,
    made: Option<Made>,
}

/// A resource of the list, as far as the rules want to know of it.
struct Listed {
    facts: Facts,
    created: Option<String>,
    /// When its page was read.
    read: u64,
}

/// A job that may be asked for, once it is known that it is to be.
struct Due {
    facts: Facts,
    /// When what is known of the resource was read.
    read: u64,
    content: Content,
    requester: UserId,
    job_id: JobId,
    number: u64,
    before: Option<Stands>,
}

pub struct Steward {
    bus: Bus,
    timing: ClientTiming,
    transport: Arc<dyn Transport>,
    known: Mutex<Known>,
    /// Told when there may be something to do.
    heard: Notify,
    /// The reads that failed, and have not been answered since: each its
    /// channel and what it asked for.
    unread: Mutex<HashSet<(&'static str, String)>>,
    ask_again: Duration,
    look_every: Duration,
}

impl Steward {
    /// A Steward on `transport`, a stream of its own that names `channels`.
    /// It asks again each `ask_again` for what it could not read or ask for, and
    /// looks at everything each `look_every`.
    pub fn new(
        transport: Arc<dyn Transport>,
        ask_again: Duration,
        look_every: Duration,
    ) -> Result<Steward, Unread> {
        let timing = ClientTiming::default();
        Ok(Steward {
            bus: Bus::new(transport.clone(), timing),
            timing,
            transport,
            known: Mutex::new(Known::new(Rules::stated()?)),
            heard: Notify::new(),
            unread: Mutex::default(),
            ask_again,
            look_every,
        })
    }

    pub(crate) fn known(&self) -> MutexGuard<'_, Known> {
        self.known.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// How many resources lack what each rule says must hold, by what was
    /// last found of each.
    pub fn counts(&self) -> Vec<(JobRule, Outcome, u64)> {
        let known = self.known();
        let rules = known.rules.rules.iter().map(|(rule, _)| *rule);
        rules
            .flat_map(|rule| Outcome::ALL.map(|outcome| (rule, outcome)))
            .map(|(rule, outcome)| {
                let count = known.count(rule, |found| Outcome::of(found) == outcome);
                (rule, outcome, count)
            })
            .collect()
    }

    /// Hear and look, until the stream is closed.
    pub async fn run(&self) -> Result<(), String> {
        let hearing = pin!(self.hear());
        let looking = pin!(self.look());
        match future::select(hearing, looking).await {
            Either::Left((heard, _)) => heard,
            Either::Right((never, _)) => match never {},
        }
    }

    // ── Hearing ────────────────────────────────────────────────────────

    async fn hear(&self) -> Result<(), String> {
        let mut events = Vec::new();
        for channel in followed() {
            events.push(
                self.transport
                    .frames(&channel)
                    .map_err(|error| error.to_string())?,
            );
        }
        let mut events = futures::stream::select_all(events);
        let mut announcements = self
            .bus
            .frames::<JobAnnounce>()
            .map_err(|error| error.to_string())?;
        let mut openings = Openings::of(self.transport.state());
        let every = |period| {
            let mut every = tokio::time::interval(period);
            every.set_missed_tick_behavior(MissedTickBehavior::Skip);
            every.reset();
            every
        };
        let (mut again, mut look) = (every(self.ask_again), every(self.look_every));
        loop {
            tokio::select! {
                // A stream that opened is listed after, and what came on it
                // is heard first.
                biased;
                opened = openings.next() => match opened {
                    Some(()) => self.known().opened(),
                    None => return Ok(()),
                },
                Some(event) = events.next() => match event {
                    Ok(Ok(frame)) => self.happened(frame.bus_frame.payload),
                    // The next look at everything makes up for it.
                    Ok(Err(refusal)) => xynolog_logging::warn(
                        "A frame refused",
                        fields(json!({ "channel": refusal.channel, "reason": refusal.reason.as_str() })),
                    ),
                    Err(_) => self.known().look_at_everything(),
                },
                Some(said) = announcements.next() => match said {
                    Ok(said) => match said.payload.job {
                        Some(job) => match HeldJob::of(&job) {
                            Ok(job) => self.known().announced(job),
                            Err(error) => self.unreadable(&said.payload.job_id, &error.to_string()),
                        },
                        None => self.known().let_go_of(&said.payload.job_id),
                    },
                    Err(StreamError::Refused(_) | StreamError::Lagged(_)) => self.known().list_over(),
                },
                _ = again.tick() => self.known().ask_again(),
                _ = look.tick() => self.known().look_at_everything(),
                else => return Ok(()),
            }
            self.heard.notify_one();
        }
    }

    fn happened(&self, payload: Map<String, Value>) {
        match read_as::<StoredEventResponse>(Value::Object(payload)) {
            Ok(event) => {
                if let Some(id) = event.resource_id {
                    self.known().hear_of(&id);
                }
            }
            Err(error) => xynolog_logging::warn(
                "An event of the record that is none",
                fields(json!({ "error": error })),
            ),
        }
    }

    fn unreadable(&self, id: &JobId, error: &str) {
        xynolog_logging::error(
            "A job that cannot be gone by",
            fields(json!({ "jobId": id, "error": error })),
        );
    }

    // ── Looking ────────────────────────────────────────────────────────

    async fn look(&self) -> std::convert::Infallible {
        loop {
            let next = self.known().next();
            let Some(next) = next else {
                self.heard.notified().await;
                continue;
            };
            let doing = async {
                match &next {
                    Next::List => self.list().await,
                    Next::LookAtEverything => self.look_at_everything().await,
                    Next::LookAt(id) => self.look_at(id).await,
                }
            };
            // The answer to what is under way may have gone with the stream,
            // and what it says of a job may be of another time.
            tokio::select! {
                () = doing => {}
                () = self.list_is_due() => self.known().put_back(&next),
            }
        }
    }

    /// Wait until the jobs are to be listed, from the first.
    async fn list_is_due(&self) {
        while !self.known().is_list_due() {
            self.heard.notified().await;
        }
    }

    /// Hold every job the queue has (JOBS.md § Following every job).
    async fn list(&self) {
        let mut after = None;
        loop {
            let request = JobListRequest {
                resource_id: None,
                after,
                limit: JOBS_PER_PAGE,
            };
            let answered = self.bus.request::<JobListRequested>(&request, None).await;
            let answered = answered.map(|answer| answer.response).map_err(Why::from);
            if let Err(Why {
                said,
                may_pass: false,
            }) = &answered
            {
                xynolog_logging::error(
                    "The Steward is idle",
                    fields(json!({ "channel": JobListRequested::NAME, "error": said })),
                );
                return self.known().list_is_refused();
            }
            let Ok(page) = self.settled::<JobListRequested, _>(&request, None, answered) else {
                tokio::time::sleep(self.timing.job_ask_again).await;
                return self.known().list_over();
            };
            let mut jobs = Vec::new();
            for job in &page.jobs {
                match HeldJob::of(job) {
                    Ok(job) => jobs.push(job),
                    Err(error) => self.unreadable(job_id_of(job), &error.to_string()),
                }
            }
            self.known().listed(jobs);
            after = page.next;
            if after.is_none() {
                return self.known().list_is_whole();
            }
        }
    }

    /// Look at every resource the record has. What the oldest lacks is asked
    /// for first, so that the newest has the newest job. By a rule that
    /// pauses, only what the newest lacks of all that is due.
    async fn look_at_everything(&self) {
        let Ok((resources, read)) = self.resources().await else {
            return self.known().try_everything_again();
        };
        let ids = resources.iter().map(|r| r.facts.resource_id.clone());
        self.known().every_resource(&ids.collect(), read);
        let mut left: HashMap<String, Due> = HashMap::new();
        for Listed { facts, read, .. } in resources {
            while let Some(id) = self.next_wanted() {
                self.look_at(&id).await;
            }
            for (rule, due) in self.consider(facts, read).await {
                left.insert(rule.name, due);
            }
        }
        let rules = self.known().rules.rules.clone();
        for (named, rule) in rules {
            let asks_for = self.known().asks_for(&rule);
            if let Some(due) = left.remove(&rule.name)
                && asks_for == AsksFor::One
            {
                self.ask(named, due).await;
            }
        }
    }

    fn next_wanted(&self) -> Option<ResourceId> {
        self.known().next_wanted()
    }

    /// Every resource of the record, the oldest first, and when the first page
    /// of them was read.
    async fn resources(&self) -> Result<(Vec<Listed>, u64), Failed> {
        let began = self.known().now();
        let mut found: Vec<Listed> = Vec::new();
        let mut had = HashSet::new();
        let mut offset = 0;
        loop {
            let read = self.known().now();
            let request = BrowseResourcesRequest {
                archived: None,
                entity_type: None,
                made_for_conversation: None,
                offset: Some(offset),
                limit: Some(RESOURCES_PER_PAGE),
            };
            let page = self
                .read::<BrowseResourcesRequested, _>(&request, None, |answer| Ok(answer.response))
                .await?;
            offset += page.resources.len() as u64;
            let is_last = page.resources.is_empty() || offset >= page.total;
            for resource in page.resources {
                // The newest come first, so one made meanwhile has the last
                // of a page come again on the next.
                if had.insert(resource.id.clone()) {
                    found.push(Listed {
                        facts: Facts::of(&resource),
                        created: resource.date_created,
                        read,
                    });
                }
            }
            if is_last {
                break;
            }
        }
        found.sort_by_cached_key(|listed| {
            let id = listed.facts.resource_id.clone();
            (listed.created.clone(), id)
        });
        Ok((found, began))
    }

    /// Look at one resource, as the record has it now.
    async fn look_at(&self, id: &ResourceId) {
        let read = self.known().now();
        let request = BrowseResourceRequest {
            resource_id: id.clone(),
        };
        let answered = match self
            .bus
            .request::<BrowseResourceRequested>(&request, None)
            .await
        {
            Ok(found) => Ok(Some(found.response.resource)),
            Err(RequestFailure::Bus(failure)) if failure.code == BusRequestErrorCode::NotFound => {
                Ok(None)
            }
            Err(failure) => Err(Why::from(failure)),
        };
        let resource =
            match self.settled::<BrowseResourceRequested, _>(&request, Some(id), answered) {
                Ok(Some(resource)) => resource,
                Ok(None) => return self.known().is_gone(id),
                Err(Failed) => {
                    let mut known = self.known();
                    let rules: Vec<JobRule> = known.rules.rules.iter().map(|(r, _)| *r).collect();
                    for named in rules {
                        known.found(id, named, Some(Found::Unread));
                    }
                    return known.try_again(id);
                }
            };
        // What a rule that pauses is asked for only at a look at everything.
        self.consider(Facts::of(&resource), read).await;
    }

    /// Do what is to be done about what a resource lacks, by each rule. What
    /// is due and not asked for, since its rule pauses, is answered.
    async fn consider(&self, facts: Facts, read: u64) -> Vec<(Rule, Due)> {
        let id = facts.resource_id.clone();
        let rules = self.known().rules.rules.clone();
        let mut left = Vec::new();
        for (named, rule) in rules {
            let Some(content) = rule.lacks(&facts).cloned() else {
                self.known().found(&id, named, None);
                continue;
            };
            let Ok(done) = self.done(&rule, &facts, &content).await else {
                self.known().found(&id, named, Some(Found::Unread));
                self.known().try_again(&id);
                continue;
            };
            let (first, does) = done;
            match does {
                Does::Waits { job, until } => {
                    self.known().wait(&id, &job, until);
                    self.known().found(&id, named, Some(Found::Waits));
                }
                Does::Later(_) => {
                    self.known().found(&id, named, Some(Found::Later));
                }
                Does::GivesUp(job) => {
                    let found = Some(Found::GivesUp(job.clone()));
                    if self.known().found(&id, named, found) {
                        xynolog_logging::warn(
                            "A rule has given up",
                            fields(json!({ "rule": named, "resourceId": id, "jobId": job })),
                        );
                    }
                }
                Does::Asks {
                    id: job_id,
                    number,
                    before,
                } => {
                    let due = Due {
                        facts: facts.clone(),
                        read,
                        content,
                        requester: first.creator,
                        job_id,
                        number,
                        before,
                    };
                    let is_asked = {
                        let known = self.known();
                        known.asks_for(&rule) == AsksFor::Everything || known.jobs.is_wanted(&id)
                    };
                    if is_asked {
                        self.ask(named, due).await;
                    } else {
                        self.known().found(&id, named, Some(Found::Later));
                        left.push((rule, due));
                    }
                }
            }
        }
        left
    }

    /// What is to be done about a content the resource lacks, and what its
    /// first event says.
    async fn done(
        &self,
        rule: &Rule,
        facts: &Facts,
        content: &Content,
    ) -> Result<(First, Does), Failed> {
        let id = &facts.resource_id;
        let first = self.first_of(id).await?;
        let waits = first
            .made
            .as_ref()
            .and_then(|made| made.waited_for(content, &self.known().jobs));
        if let Some(waits) = waits {
            return Ok((first, waits));
        }
        let id_of = |number| job_id(&rule.name, id, &content.checksum, number);
        let held = |job: &JobId| {
            let known = self.known();
            let job = known.jobs.get(job)?;
            Some(Stands::held(job, &content.checksum))
        };
        // By the queue alone, as far as it goes; and then by the log, which is
        // read where the queue does not have a job.
        let by_the_queue = does(rule, Timestamp::now(), id_of, |job| {
            held(job).map(Some).ok_or(())
        });
        if let Ok(does) = by_the_queue {
            return Ok((first, does));
        }
        let by_the_log = |events: &[AttributedEvent]| {
            does(rule, Timestamp::now(), id_of, |job| match held(job) {
                Some(stands) => Ok(Some(stands)),
                None => Ok(Stands::told(&told_of(events, job)?, job, &content.checksum)),
            })
        };
        let does = self.log_of(id, by_the_log).await?;
        Ok((first, does))
    }

    /// Ask for a job, unless something was heard of the resource since it was
    /// read: it is then to be looked at already.
    async fn ask(&self, named: JobRule, due: Due) {
        let id = &due.facts.resource_id;
        if !self.known().is_fresh(id, due.read) {
            return;
        }
        let job = job_for(id, &due.content)
            .expect("a rule asks for the text of a type whose text is derived");
        let mut line = json!({
            "rule": named, "resourceId": id, "jobId": due.job_id, "number": due.number,
        });
        if let Some(before) = due.before {
            line["before"] = json!(before.as_str());
        }
        let command = JobAskCommand {
            _user_id: None,
            job_id: due.job_id.clone(),
            requester: due.requester,
            rule: named,
            job: job.into(),
        };
        match self.bus.request::<JobAsk>(&command, None).await {
            Ok(_) => {
                xynolog_logging::info("A job asked for by a rule", fields(line));
                let mut known = self.known();
                known.wait(id, &due.job_id, Until::Over);
                known.found(id, named, Some(Found::Waits));
            }
            Err(error) => {
                line["error"] = json!(error.to_string());
                xynolog_logging::warn("A job could not be asked for", fields(line));
                let mut known = self.known();
                known.found(id, named, Some(Found::Later));
                known.try_again(id);
            }
        }
    }

    // ── The reads ──────────────────────────────────────────────────────

    /// What the first event of a resource's log says of it.
    async fn first_of(&self, id: &ResourceId) -> Result<First, Failed> {
        let request = BrowseEventsRequest {
            resource_id: id.clone(),
            r#type: None,
            user_id: None,
            limit: Some(1),
        };
        self.read::<BrowseEventsRequested, _>(&request, Some(id), |answer| {
            let first = answer.response.events.first();
            first_said(first.ok_or("the resource's log has no first event")?)
        })
        .await
    }

    /// What `told` makes of the events of a resource's log that are of jobs.
    /// They are read a type at a time: its other events, which can be many, are
    /// not asked for.
    async fn log_of<T>(
        &self,
        id: &ResourceId,
        told: impl FnOnce(&[AttributedEvent]) -> Result<T, String>,
    ) -> Result<T, Failed> {
        let of_type = |event_type: Option<&str>| BrowseEventsRequest {
            resource_id: id.clone(),
            r#type: event_type.map(str::to_owned),
            user_id: None,
            limit: None,
        };
        let types = [
            JobAssigned::NAME,
            JobCompleted::NAME,
            JobFailed::NAME,
            JobCancelled::NAME,
        ];
        let reads = types.map(|event_type| {
            let request = of_type(Some(event_type));
            async move {
                self.read::<BrowseEventsRequested, _>(&request, Some(id), |answer| {
                    Ok(answer.response.events)
                })
                .await
            }
        });
        let events = try_join_all(reads).await?.concat();
        // The four are one read of the log, and it is that which fails where a
        // line cannot be gone by.
        let told = told(&events).map_err(Why::from);
        self.settled::<BrowseEventsRequested, T>(&of_type(None), Some(id), told)
    }

    /// What `told` makes of the answer to a read, `of` a resource where it is
    /// of one.
    async fn read<R: Request, T>(
        &self,
        request: &R::Payload,
        of: Option<&ResourceId>,
        told: impl FnOnce(<R::Result as Channel>::Payload) -> Result<T, String>,
    ) -> Result<T, Failed> {
        let answered = self.bus.request::<R>(request, None).await;
        let answered = answered.map_err(Why::from);
        let told = answered.and_then(|answer| told(answer).map_err(Why::from));
        self.settled::<R, T>(request, of, told)
    }

    /// What came of a read. One that failed is logged, once until that read
    /// is answered.
    fn settled<R: Request, T>(
        &self,
        request: &R::Payload,
        of: Option<&ResourceId>,
        answered: Result<T, Why>,
    ) -> Result<T, Failed> {
        let asked = serde_json::to_string(request).expect("a request serializes");
        let read = (R::NAME, asked);
        let mut unread = self.unread.lock().unwrap_or_else(|p| p.into_inner());
        match answered {
            Ok(answer) => {
                unread.remove(&read);
                Ok(answer)
            }
            Err(Why { said, .. }) => {
                if unread.insert(read) {
                    xynolog_logging::warn(
                        "A read of the record failed",
                        fields(json!({ "channel": R::NAME, "resourceId": of, "error": said })),
                    );
                }
                Err(Failed)
            }
        }
    }
}

fn job_id_of(job: &xynolog::types::Job) -> &JobId {
    use xynolog::types::Job;
    match job {
        Job::JobPending(job) => &job.metadata.id,
        Job::JobRunning(job) => &job.metadata.id,
        Job::JobComplete(job) => &job.metadata.id,
        Job::JobFailed(job) => &job.metadata.id,
        Job::JobCancelled(job) => &job.metadata.id,
    }
}

/// An event's payload, as its type has it.
fn payload_of<T: DeserializeOwned>(event: &AttributedEvent) -> Result<T, String> {
    serde_json::from_value(Value::Object(event.payload.clone()))
        .map_err(|error| format!("the {} event {}: {error}", event.r#type, event.id))
}

fn first_said(event: &AttributedEvent) -> Result<First, String> {
    let (creator, made) = match event.r#type.as_str() {
        YieldCreated::NAME => {
            let created: ResourceCreatedPayload = payload_of(event)?;
            let checksum = created.content_checksum;
            let made = created.job_id.map(|by| Made { by, checksum });
            (created.creator, made)
        }
        YieldCloned::NAME => (payload_of::<ResourceClonedPayload>(event)?.creator, None),
        other => return Err(format!("a resource's log begins with a {other}")),
    };
    let id = match creator {
        Agent::AgentPerson(person) => person.id,
        Agent::AgentSoftware(software) => software.id,
    };
    Ok(First {
        creator: UserId::new(id).map_err(|error| error.to_string())?,
        made,
    })
}

/// What `events` tell of the job `id`. A line of another job is passed over
/// with nothing of it read but whose it is: a log is older than the software
/// that reads it, and keeps jobs of kinds there are no more.
fn told_of(events: &[AttributedEvent], id: &JobId) -> Result<Vec<Told>, String> {
    events
        .iter()
        .filter(|event| event.payload.get("jobId") == Some(&json!(id)))
        .map(|event| {
            Ok(Told {
                job_id: id.clone(),
                sequence: event.metadata.sequence_number,
                what: what_of(event)?,
            })
        })
        .collect()
}

/// What an event of a job tells of it.
fn what_of(event: &AttributedEvent) -> Result<What, String> {
    let how = match event.r#type.as_str() {
        JobAssigned::NAME => return Ok(What::Assigned),
        JobCompleted::NAME => {
            let result: Option<JobResult> = member(event, "result")?;
            End::Completed {
                content_checksum: result.as_ref().and_then(content_of),
            }
        }
        JobFailed::NAME => {
            if member(event, "willRetry")? == Some(true) {
                return Ok(What::PutBack);
            }
            End::Failed(member(event, "failureClass")?)
        }
        JobCancelled::NAME => End::Cancelled,
        other => return Err(format!("a {other} was not asked for")),
    };
    let at = event.timestamp.parse();
    let at = at.map_err(|error| format!("the time of the event {}: {error}", event.id))?;
    Ok(What::Ended { at, how })
}

/// What an event's payload has under `name`, or none where it has nothing.
fn member<T: DeserializeOwned>(event: &AttributedEvent, name: &str) -> Result<Option<T>, String> {
    let stated = event.payload.get(name);
    let read = stated.map(|stated| serde_json::from_value(stated.clone()));
    read.transpose()
        .map_err(|error| format!("{name} of the {} event {}: {error}", event.r#type, event.id))
}

/// Each opening of a stream, the first and each after a drop.
struct Openings {
    states: watch::Receiver<ConnectionState>,
    is_first: bool,
}

impl Openings {
    fn of(states: watch::Receiver<ConnectionState>) -> Openings {
        Openings {
            states,
            is_first: true,
        }
    }

    /// The next opening; none once the stream is closed.
    async fn next(&mut self) -> Option<()> {
        // What it is when it is first looked at is news as well.
        if std::mem::take(&mut self.is_first) {
            self.states.mark_changed();
        }
        loop {
            self.states.changed().await.ok()?;
            match *self.states.borrow_and_update() {
                // A state that was open and is open again was something else
                // between the two looks.
                ConnectionState::Open => return Some(()),
                ConnectionState::Closed => return None,
                _ => {}
            }
        }
    }
}
