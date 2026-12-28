//! What the Steward has heard, and what it is to do about it (STEWARD.md
//! § When it looks). It is told of the stream, of the jobs and of events,
//! and says what is to be done next. It asks for nothing itself.

use crate::jobs::{AsksFor, HeldJob, Jobs, State, Until};
use crate::rules::{Rule, Rules};
use serde_json::json;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use xynolog::types::{JobId, JobRule, ResourceId};

/// What is to be done next.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Next {
    /// The jobs the queue has are to be listed, from the first.
    List,
    LookAtEverything,
    LookAt(ResourceId),
}

/// What was last found of something a resource lacks, by one rule.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Found {
    Waits,
    Later,
    GivesUp(JobId),
    Unread,
}

/// How far the listing of the jobs the queue has is.
#[derive(Debug)]
enum Listing {
    /// It is to be begun, or begun over.
    Due,
    UnderWay {
        /// Each job a page gave, or that was announced since the listing
        /// began, which the list may not have, or may have as it was.
        heard_of: HashSet<JobId>,
    },
    /// It was refused for good, and is begun over at the next look at
    /// everything.
    Refused,
    /// Every job is held.
    Whole,
    /// The stream has not opened.
    NotBegun,
}

pub struct Known {
    pub rules: Rules,
    pub jobs: Jobs,
    listing: Listing,
    /// How many things it has heard: what orders them.
    heard: u64,
    /// When each resource was last heard of.
    heard_of: HashMap<ResourceId, u64>,
    to_look_at: BTreeSet<(u64, ResourceId)>,
    is_everything_due: bool,
    /// The resources that wait for each job, and until when.
    waited_for: HashMap<JobId, BTreeSet<(ResourceId, Until)>>,
    /// The rules that pause, by their names.
    pausing: BTreeSet<String>,
    /// What could not be read or asked for, and is when it is time to ask again.
    again: BTreeSet<ResourceId>,
    is_everything_again: bool,
    found: HashMap<ResourceId, BTreeMap<String, Found>>,
}

impl Known {
    pub fn new(rules: Rules) -> Known {
        Known {
            rules,
            jobs: Jobs::default(),
            listing: Listing::NotBegun,
            heard: 0,
            heard_of: HashMap::new(),
            to_look_at: BTreeSet::new(),
            is_everything_due: false,
            waited_for: HashMap::new(),
            pausing: BTreeSet::new(),
            again: BTreeSet::new(),
            is_everything_again: false,
            found: HashMap::new(),
        }
    }

    // ── What it is told ────────────────────────────────────────────────

    /// The stream opened, or frames of it were missed: what was said
    /// meanwhile is not said again.
    pub fn opened(&mut self) {
        self.list_over();
        self.is_everything_due = true;
    }

    /// Something was said of a job, and of which cannot be known.
    pub fn list_over(&mut self) {
        self.listing = Listing::Due;
    }

    /// Every resource is to be looked at, for which every job is to be held.
    pub fn look_at_everything(&mut self) {
        self.is_everything_due = true;
        if matches!(self.listing, Listing::Refused) {
            self.listing = Listing::Due;
        }
    }

    /// Something happened to a resource, which is to be looked at. What was
    /// read of it before is no longer gone by.
    pub fn hear_of(&mut self, id: &ResourceId) {
        self.heard += 1;
        if let Some(before) = self.heard_of.insert(id.clone(), self.heard) {
            self.to_look_at.remove(&(before, id.clone()));
        }
        self.to_look_at.insert((self.heard, id.clone()));
    }

    /// It is time to ask again: what failed is tried again.
    pub fn ask_again(&mut self) {
        for id in std::mem::take(&mut self.again) {
            self.hear_of(&id);
        }
        self.is_everything_due |= std::mem::take(&mut self.is_everything_again);
    }

    /// The queue says how a job stands.
    pub fn announced(&mut self, job: HeldJob) {
        self.is_said_of(&job.id);
        self.take(job);
    }

    /// The queue says that it has a job no longer.
    pub fn let_go_of(&mut self, id: &JobId) {
        self.is_said_of(id);
        self.gone(id);
    }

    /// The queue said something of a job: a page read before that may have the
    /// job as it was.
    fn is_said_of(&mut self, id: &JobId) {
        if let Listing::UnderWay { heard_of } = &mut self.listing {
            heard_of.insert(id.clone());
        }
    }

    fn take(&mut self, job: HeldJob) {
        let (id, rule) = (job.id.clone(), job.rule.clone());
        let was_pending = |held: &HeldJob| held.state == State::Pending;
        let comes_to_want =
            job.is_mark && was_pending(&job) && !self.jobs.get(&id).is_some_and(was_pending);
        let resource_id = job.resource_id.clone();
        if !self.jobs.take(job) {
            return;
        }
        if comes_to_want {
            self.hear_of(&resource_id);
        }
        self.look_at_what_waited_for(&id);
        if let Some(rule) = rule {
            self.see_whether_pauses(&rule);
        }
    }

    fn gone(&mut self, id: &JobId) {
        let rule = self.jobs.get(id).and_then(|job| job.rule.clone());
        self.jobs.let_go_of(id);
        self.look_at_what_waited_for(id);
        if let Some(rule) = rule {
            self.see_whether_pauses(&rule);
        }
    }

    /// A job stands otherwise, or the queue has it no longer: what waited for
    /// it and does no more is looked at.
    fn look_at_what_waited_for(&mut self, id: &JobId) {
        let Some(waiting) = self.waited_for.remove(id) else {
            return;
        };
        let (waits_still, waited): (BTreeSet<_>, BTreeSet<_>) =
            waiting.into_iter().partition(|(_, until)| {
                let held = self.jobs.get(id);
                held.is_some_and(|held| held.is_waited_for(*until))
            });
        if !waits_still.is_empty() {
            self.waited_for.insert(id.clone(), waits_still);
        }
        for (resource_id, _) in waited {
            self.hear_of(&resource_id);
        }
    }

    /// Whether a rule pauses now, which is told where it did not before, and
    /// where it goes on. What was not asked for by it meanwhile then is.
    fn see_whether_pauses(&mut self, rule: &str) {
        if !self.has_every_job() {
            return;
        }
        let after = self.rules.pause_after_count;
        if self.jobs.asks_for(rule, after) != AsksFor::Everything {
            if self.pausing.insert(rule.to_owned()) {
                xynolog_logging::warn("A rule pauses", fields(json!({ "rule": rule })));
            }
        } else if self.pausing.remove(rule) {
            xynolog_logging::info("A rule goes on", fields(json!({ "rule": rule })));
            self.is_everything_due = true;
        }
    }

    // ── The listing of the jobs ────────────────────────────────────────

    /// Whether the jobs are to be listed, from the first.
    pub fn is_list_due(&self) -> bool {
        matches!(self.listing, Listing::Due)
    }

    /// A page of the list that is under way.
    pub fn listed(&mut self, page: Vec<HeldJob>) {
        for job in page {
            let Listing::UnderWay { heard_of } = &mut self.listing else {
                return;
            };
            let was_heard_of = !heard_of.insert(job.id.clone());
            // One the queue let go of since is not brought back.
            if !was_heard_of || self.jobs.get(&job.id).is_some() {
                self.take(job);
            }
        }
    }

    /// The list that is under way is whole: a job it has not, and nothing was
    /// said of since it began, is one the queue let go of.
    pub fn list_is_whole(&mut self) {
        let Listing::UnderWay { heard_of } = &mut self.listing else {
            return;
        };
        let heard_of = std::mem::take(heard_of);
        self.listing = Listing::Whole;
        let held = self.jobs.ids();
        let gone: Vec<JobId> = held.filter(|id| !heard_of.contains(*id)).cloned().collect();
        for id in gone {
            self.gone(&id);
        }
        let rules = self.rules.rules.iter();
        let names: Vec<String> = rules.map(|(_, rule)| rule.name.clone()).collect();
        for name in names {
            self.see_whether_pauses(&name);
        }
    }

    // ── What is to be done ─────────────────────────────────────────────

    /// What is to be done next, which is done then.
    pub fn next(&mut self) -> Option<Next> {
        if self.is_list_due() {
            let heard_of = HashSet::new();
            self.listing = Listing::UnderWay { heard_of };
            return Some(Next::List);
        }
        if !self.has_every_job() {
            return None;
        }
        if std::mem::take(&mut self.is_everything_due) {
            // No read is under way, so what was heard before this is older
            // than any that is to come.
            let heard = self.to_look_at.iter().map(|(at, id)| (id.clone(), *at));
            self.heard_of = heard.collect();
            return Some(Next::LookAtEverything);
        }
        let (_, id) = self.to_look_at.pop_first()?;
        Some(Next::LookAt(id))
    }

    /// What was to be done was given up, for the list of the jobs, and is to
    /// be done after it.
    pub fn put_back(&mut self, next: &Next) {
        match next {
            Next::List => {}
            Next::LookAtEverything => self.is_everything_due = true,
            Next::LookAt(id) => self.hear_of(id),
        }
    }

    /// A resource to look at that somebody's job waits on, which is not left
    /// for a look at everything to end.
    pub fn next_wanted(&mut self) -> Option<ResourceId> {
        let wanted = self
            .to_look_at
            .iter()
            .find(|(_, id)| self.jobs.is_wanted(id))?
            .clone();
        self.to_look_at.remove(&wanted);
        Some(wanted.1)
    }

    /// Whether every job the queue has is held. Until then nothing is asked
    /// for, and what is looked at is looked at again.
    pub fn has_every_job(&self) -> bool {
        matches!(self.listing, Listing::Whole)
    }

    /// Now, among the things it hears.
    pub fn now(&self) -> u64 {
        self.heard
    }

    /// Whether what was read of a resource as of `read` is no older than what
    /// was heard of it. Where it is not, the resource is to be looked at
    /// already.
    pub fn is_fresh(&self, id: &ResourceId, read: u64) -> bool {
        self.heard_of.get(id).is_none_or(|heard| *heard <= read)
    }

    /// How much a rule asks for.
    pub fn asks_for(&self, rule: &Rule) -> AsksFor {
        if !self.pausing.contains(&rule.name) {
            return AsksFor::Everything;
        }
        self.jobs.asks_for(&rule.name, self.rules.pause_after_count)
    }

    // ── What came of a look ────────────────────────────────────────────

    /// A resource waits for `job`, `until` then. Where that has come already,
    /// the resource is to be looked at.
    pub fn wait(&mut self, id: &ResourceId, job: &JobId, until: Until) {
        let held = self.jobs.get(job);
        if held.is_some_and(|held| !held.is_waited_for(until)) {
            return self.hear_of(id);
        }
        self.waited_for
            .entry(job.clone())
            .or_default()
            .insert((id.clone(), until));
    }

    /// The resource could not be read, or what it lacks not asked for.
    pub fn try_again(&mut self, id: &ResourceId) {
        self.again.insert(id.clone());
    }

    /// The list of the resources could not be read.
    pub fn try_everything_again(&mut self) {
        self.is_everything_again = true;
    }

    /// The list of the jobs was refused, and would be if it were asked for
    /// again soon.
    pub fn list_is_refused(&mut self) {
        self.listing = Listing::Refused;
    }

    /// What was found of what a resource lacks by a rule; none where it lacks
    /// nothing. Whether that was not known.
    pub fn found(&mut self, id: &ResourceId, rule: JobRule, found: Option<Found>) -> bool {
        let of_it = self.found.entry(id.clone()).or_default();
        let before = match found.clone() {
            Some(found) => of_it.insert(rule.as_str().to_owned(), found),
            None => of_it.remove(rule.as_str()),
        };
        if of_it.is_empty() {
            self.found.remove(id);
        }
        before != found
    }

    /// The record has the resource no longer.
    pub fn is_gone(&mut self, id: &ResourceId) {
        self.found.remove(id);
    }

    /// Every resource the record had as of `read`: what was found of another,
    /// and not heard of since, is found no longer.
    pub fn every_resource(&mut self, ids: &HashSet<ResourceId>, read: u64) {
        let gone: Vec<ResourceId> = self
            .found
            .keys()
            .filter(|id| !ids.contains(*id) && self.is_fresh(id, read))
            .cloned()
            .collect();
        for id in gone {
            self.is_gone(&id);
        }
    }

    /// How many resources each outcome was last found of, by one rule.
    pub fn count(&self, rule: JobRule, is_it: impl Fn(&Found) -> bool) -> u64 {
        self.found
            .values()
            .filter(|found| found.get(rule.as_str()).is_some_and(&is_it))
            .count() as u64
    }
}

/// A line's facts, with who says it.
pub fn fields(mut facts: serde_json::Value) -> serde_json::Value {
    facts["component"] = json!("steward");
    facts
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::jobs::End;
    use xynolog::types::FailureClass;

    const RULE: &str = "resource-text";

    fn resource(name: &str) -> ResourceId {
        ResourceId::new(name).expect("a resource's id")
    }

    fn id(name: &str) -> JobId {
        JobId::new(name).expect("a job's id")
    }

    /// A job by the rule, on a resource of its own.
    fn job(name: &str, revision: u64, state: State) -> HeldJob {
        HeldJob {
            id: id(name),
            revision,
            resource_id: resource(&format!("of-{name}")),
            rule: Some(RULE.to_owned()),
            is_mark: false,
            by_name: false,
            state,
        }
    }

    fn failed(name: &str, revision: u64, at: &str) -> HeldJob {
        let how = End::Failed(Some(FailureClass::Transient));
        let at = at.parse().expect("a time");
        job(name, revision, State::Ended { at, how })
    }

    fn new() -> Known {
        Known::new(Rules::stated().expect("the rules"))
    }

    /// One whose stream has opened, that found these jobs in the queue, and
    /// has looked at everything.
    fn with(jobs: Vec<HeldJob>) -> Known {
        let mut known = new();
        known.opened();
        assert_eq!(known.next(), Some(Next::List));
        known.listed(jobs);
        known.list_is_whole();
        assert_eq!(known.next(), Some(Next::LookAtEverything));
        assert_eq!(known.next(), None);
        known
    }

    #[test]
    fn nothing_is_looked_at_until_every_job_is_held() {
        let mut known = new();
        known.hear_of(&resource("a"));
        known.look_at_everything();
        assert_eq!(known.next(), None, "its stream has not opened");
        known.opened();
        assert_eq!(known.next(), Some(Next::List));
        assert_eq!(known.next(), None, "the list is on its way");
        known.list_is_whole();
        assert_eq!(known.next(), Some(Next::LookAtEverything));
        assert_eq!(known.next(), Some(Next::LookAt(resource("a"))));
        assert_eq!(known.next(), None);
    }

    #[test]
    fn what_was_given_up_for_the_list_is_done_after_it() {
        let mut known = with(Vec::new());
        for next in [Next::LookAt(resource("x")), Next::LookAtEverything] {
            known.list_over();
            known.put_back(&next);
            assert_eq!(known.next(), Some(Next::List));
            known.list_is_whole();
            assert_eq!(known.next(), Some(next));
            assert_eq!(known.next(), None);
        }
    }

    #[test]
    fn a_list_refused_for_good_is_asked_for_at_the_next_look_at_everything() {
        let mut known = new();
        known.opened();
        assert_eq!(known.next(), Some(Next::List));
        known.list_is_refused();
        known.ask_again();
        assert_eq!(known.next(), None);
        known.look_at_everything();
        assert_eq!(known.next(), Some(Next::List));
    }

    #[test]
    fn a_job_that_is_waited_for_no_longer_has_what_waited_for_it_looked_at() {
        let running = |by_hand, stop_asked| State::Running {
            by_hand,
            stop_asked,
        };
        let cancelled = State::Ended {
            at: "2026-01-01T00:00:00Z".parse().expect("a time"),
            how: End::Cancelled,
        };
        for until in [Until::NotOpen, Until::Over] {
            for over in [running(false, true), cancelled.clone()] {
                let mut known = with(vec![job("a", 1, State::Pending)]);
                known.wait(&resource("x"), &id("a"), until);
                known.announced(job("a", 2, running(false, false)));
                assert_eq!(known.next(), None, "a worker has it");
                known.announced(job("a", 3, over));
                assert_eq!(known.next(), Some(Next::LookAt(resource("x"))));
            }
            let mut known = with(vec![job("a", 1, State::Pending)]);
            known.wait(&resource("x"), &id("a"), until);
            known.let_go_of(&id("a"));
            assert_eq!(known.next(), Some(Next::LookAt(resource("x"))));
        }
    }

    #[test]
    fn a_job_somebody_took_by_hand_is_waited_for_by_what_they_can_make_alone() {
        let by_hand = State::Running {
            by_hand: true,
            stop_asked: false,
        };
        let mut known = with(vec![job("a", 1, State::Pending)]);
        known.wait(&resource("x"), &id("a"), Until::NotOpen);
        known.wait(&resource("y"), &id("a"), Until::Over);
        known.announced(job("a", 2, by_hand.clone()));
        assert_eq!(known.next(), Some(Next::LookAt(resource("x"))));
        assert_eq!(known.next(), None);
        // It got further, and nobody looks again for that.
        known.announced(job("a", 3, by_hand));
        assert_eq!(known.next(), None);
        known.let_go_of(&id("a"));
        assert_eq!(known.next(), Some(Next::LookAt(resource("y"))));
    }

    #[test]
    fn a_job_that_ended_before_it_was_waited_for_is_not_waited_for() {
        let mut known = with(vec![failed("a", 1, "2026-01-01T00:00:00Z")]);
        known.wait(&resource("x"), &id("a"), Until::Over);
        assert_eq!(known.next(), Some(Next::LookAt(resource("x"))));
    }

    #[test]
    fn what_was_read_before_the_last_thing_heard_is_not_gone_by() {
        let mut known = with(Vec::new());
        let read = known.now();
        assert!(known.is_fresh(&resource("x"), read));
        known.hear_of(&resource("y"));
        assert!(known.is_fresh(&resource("x"), read));
        known.hear_of(&resource("x"));
        assert!(!known.is_fresh(&resource("x"), read));
        assert!(known.is_fresh(&resource("x"), known.now()));
    }

    #[test]
    fn a_resource_heard_of_often_is_looked_at_once() {
        let mut known = with(Vec::new());
        for name in ["x", "y", "x"] {
            known.hear_of(&resource(name));
        }
        assert_eq!(known.next(), Some(Next::LookAt(resource("y"))));
        assert_eq!(known.next(), Some(Next::LookAt(resource("x"))));
        assert_eq!(known.next(), None);
    }

    #[test]
    fn a_mark_job_has_its_resource_looked_at_as_it_comes_to_wait_and_not_after() {
        let mark = |revision, state| HeldJob {
            rule: None,
            is_mark: true,
            ..job("a", revision, state)
        };
        let mut known = with(Vec::new());
        known.announced(mark(1, State::Pending));
        assert_eq!(known.next_wanted(), Some(resource("of-a")));
        known.announced(mark(2, State::Pending));
        assert_eq!(known.next(), None);
        known.announced(mark(
            3,
            State::Running {
                by_hand: false,
                stop_asked: false,
            },
        ));
        assert_eq!(known.next(), None);
        known.announced(mark(4, State::Pending));
        assert_eq!(known.next(), Some(Next::LookAt(resource("of-a"))));
    }

    #[test]
    fn what_failed_is_done_again_when_it_is_time_to_ask_again_and_not_before() {
        let mut known = with(Vec::new());
        known.try_again(&resource("x"));
        known.try_everything_again();
        assert_eq!(known.next(), None);
        known.ask_again();
        assert_eq!(known.next(), Some(Next::LookAtEverything));
        assert_eq!(known.next(), Some(Next::LookAt(resource("x"))));
        known.ask_again();
        assert_eq!(known.next(), None);
    }

    #[test]
    fn a_rule_that_goes_on_has_everything_looked_at() {
        let at = |second| format!("2026-01-01T00:00:{second:02}Z");
        let count = new().rules.pause_after_count;
        let jobs = (0..count).map(|n| failed(&format!("job-{n}"), 1, &at(n)));
        let mut known = with(jobs.collect());
        let rule = known.rules.rules[0].1.clone();
        assert_eq!(known.asks_for(&rule), AsksFor::One);
        known.announced(job("more", 1, State::Pending));
        assert_eq!(known.asks_for(&rule), AsksFor::Nothing);
        let how = End::Completed {
            content_checksum: None,
        };
        let at = at(59).parse().expect("a time");
        known.announced(job("more", 2, State::Ended { at, how }));
        assert_eq!(known.asks_for(&rule), AsksFor::Everything);
        assert_eq!(known.next(), Some(Next::LookAtEverything));
    }

    #[test]
    fn a_resource_is_counted_by_what_was_last_found_of_it() {
        let rule = JobRule::ResourceText;
        let mut known = with(Vec::new());
        let gives_up = Found::GivesUp(id("a"));
        assert!(known.found(&resource("x"), rule, Some(gives_up.clone())));
        assert!(!known.found(&resource("x"), rule, Some(gives_up.clone())));
        assert_eq!(known.count(rule, |found| *found == gives_up), 1);
        known.every_resource(&HashSet::from([resource("x")]), known.now());
        assert_eq!(known.count(rule, |_| true), 1);
        let read = known.now();
        known.hear_of(&resource("x"));
        known.every_resource(&HashSet::new(), read);
        assert_eq!(known.count(rule, |_| true), 1, "it is newer than the list");
        known.every_resource(&HashSet::new(), known.now());
        assert_eq!(known.count(rule, |_| true), 0);
    }
}
