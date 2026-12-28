//! What this dispatcher has yet to announce of each job, and what it has
//! (JOBS.md § `job:announce`).

use std::collections::{HashMap, HashSet, VecDeque};
use xynolog_dispatcher_handlers::record::Version;

/// The last record of a job known to have been written, where one is, and
/// whether it, or a later one, has been announced.
struct Known {
    version: Option<Version>,
    is_said: bool,
}

/// The jobs to announce, in turn, and what is known of each this dispatcher
/// has announced or is to. No job is in it, only its id: a job is read when
/// it is announced, so what is said of it is how it stands by then.
#[derive(Default)]
pub struct Announcing {
    /// The next first, and each once.
    turns: VecDeque<String>,
    known: HashMap<String, Known>,
    /// Those a request named that the queue does not have.
    gone: HashSet<String>,
}

impl Announcing {
    /// A change of the job is written, as `version`.
    pub fn changed(&mut self, id: &str, version: Version) {
        self.is_to_be_said(id, Some(version));
    }

    fn is_to_be_said(&mut self, id: &str, version: Option<Version>) {
        let known = self.known.entry(id.to_owned()).or_insert(Known {
            version: None,
            is_said: false,
        });
        known.version = known.version.take().max(version);
        known.is_said = false;
        self.has_turn(id);
    }

    fn has_turn(&mut self, id: &str) {
        if !self.turns.iter().any(|turn| turn == id) {
            self.turns.push_back(id.to_owned());
        }
    }

    /// The job is to be announced again as it stands.
    pub fn again(&mut self, id: &str) {
        self.is_to_be_said(id, None);
    }

    /// A request named a job that the queue does not have.
    pub fn gone(&mut self, id: &str) {
        self.gone.insert(id.to_owned());
        self.has_turn(id);
    }

    /// Whether the queue was asked for such a job, and that it has none is yet
    /// to be said.
    pub fn is_gone(&self, id: &str) -> bool {
        self.gone.contains(id)
    }

    /// Give each of those its turn again that nobody was told of yet.
    pub fn again_of_those_gone(&mut self) {
        for id in self.gone.clone() {
            self.has_turn(&id);
        }
    }

    /// The job is delivered as it stands at `version`, and is announced
    /// unless it has been so already or is to be.
    pub fn delivered(&mut self, id: &str, version: Version) {
        let version = Some(version);
        if self
            .known
            .get(id)
            .is_none_or(|known| known.version < version)
        {
            self.is_to_be_said(id, version);
        }
    }

    /// The lease of the job is looked at, which stands at `version` and
    /// `has_ended` or not: one whose last announcement was not taken gets its
    /// turn again. Answers whether the lease can be settled, which it can
    /// once the job's end is announced. Past what was announced, an open job
    /// has only checkpointed, and nobody is told of that.
    pub fn looked_at(&mut self, id: &str, version: Version, has_ended: bool) -> bool {
        let version = Some(version);
        let is_said = self
            .known
            .get(id)
            .is_some_and(|known| known.is_said && (known.version >= version || !has_ended));
        if !is_said {
            self.is_to_be_said(id, version);
        }
        has_ended && is_said
    }

    /// The job whose turn it is.
    pub fn next(&mut self) -> Option<String> {
        self.turns.pop_front()
    }

    /// The job was announced as it stood at `version`, so the queue has it. A
    /// later change of it is still to be.
    pub fn said(&mut self, id: &str, version: Version) {
        self.gone.remove(id);
        let version = Some(version);
        if let Some(known) = self.known.get_mut(id)
            && known.version <= version
        {
            *known = Known {
                version,
                is_said: true,
            };
        }
    }

    /// The last record of the job known to have been written.
    pub fn version_of(&self, id: &str) -> Option<Version> {
        self.known.get(id)?.version.clone()
    }

    /// That the queue has no such job is said, or it is not to be, and `last`
    /// is its last record that was known: nothing more is said of the job. Of
    /// one that was made again since, all is.
    pub fn forget(&mut self, id: &str, last: Option<&Version>) {
        self.gone.remove(id);
        if self
            .known
            .get(id)
            .is_none_or(|known| known.version.as_ref() <= last)
        {
            self.turns.retain(|turn| turn != id);
            self.known.remove(id);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn turns(announcing: &mut Announcing) -> Vec<String> {
        std::iter::from_fn(|| announcing.next()).collect()
    }

    /// The record of a job that was written so many times.
    fn written(revision: u64) -> Version {
        Version {
            created: "2026-10-02T00:00:00.000Z".to_owned(),
            revision,
        }
    }

    /// The first record of a job made again under the same id.
    fn made_again() -> Version {
        Version {
            created: "2026-10-04T00:00:00.000Z".to_owned(),
            revision: 1,
        }
    }

    #[test]
    fn a_job_that_changes_twice_before_its_turn_has_one_and_keeps_its_place() {
        let mut announcing = Announcing::default();
        announcing.changed("a", written(1));
        announcing.changed("b", written(1));
        announcing.changed("a", written(2));
        assert_eq!(turns(&mut announcing), ["a", "b"]);
    }

    #[test]
    fn a_delivered_job_is_announced_unless_it_has_been_as_it_stands_or_is_to_be() {
        let mut announcing = Announcing::default();
        // One this dispatcher knows nothing of, as after a restart.
        announcing.delivered("a", written(3));
        assert_eq!(turns(&mut announcing), ["a"]);
        // It is being announced.
        announcing.delivered("a", written(3));
        assert_eq!(turns(&mut announcing), [] as [&str; 0]);
        announcing.said("a", written(3));
        announcing.delivered("a", written(3));
        assert_eq!(turns(&mut announcing), [] as [&str; 0]);
        // It checkpointed, and its lease ran out.
        announcing.delivered("a", written(4));
        assert_eq!(turns(&mut announcing), ["a"]);
    }

    #[test]
    fn a_change_made_while_the_one_before_is_announced_is_still_to_be() {
        let mut announcing = Announcing::default();
        announcing.changed("a", written(1));
        assert_eq!(announcing.next().as_deref(), Some("a"));
        announcing.changed("a", written(2));
        announcing.said("a", written(1));
        assert!(!announcing.looked_at("a", written(2), true));
        assert_eq!(turns(&mut announcing), ["a"]);
        announcing.said("a", written(2));
        assert!(announcing.looked_at("a", written(2), true));
        assert_eq!(turns(&mut announcing), [] as [&str; 0]);
    }

    #[test]
    fn what_was_not_taken_gets_its_turn_when_its_lease_is_looked_at() {
        let mut announcing = Announcing::default();
        announcing.changed("a", written(2));
        assert_eq!(turns(&mut announcing), ["a"]);
        for _ in 0..2 {
            assert!(!announcing.looked_at("a", written(2), false));
            assert_eq!(turns(&mut announcing), ["a"]);
        }
    }

    /// An open job's checkpoint is not announced, however often its lease is
    /// looked at. An end always is, and its lease is held until then.
    #[test]
    fn a_lease_is_settled_once_the_end_is_announced_and_a_checkpoint_never_is() {
        let mut announcing = Announcing::default();
        announcing.changed("a", written(2));
        assert_eq!(turns(&mut announcing), ["a"]);
        announcing.said("a", written(2));
        assert!(!announcing.looked_at("a", written(3), false));
        assert_eq!(turns(&mut announcing), [] as [&str; 0]);

        assert!(!announcing.looked_at("a", written(4), true));
        assert_eq!(turns(&mut announcing), ["a"]);
        announcing.said("a", written(4));
        assert!(announcing.looked_at("a", written(4), true));
    }

    /// The queue had none as it was named, and has it by the time that is said.
    #[test]
    fn a_job_that_was_said_as_it_stands_is_not_gone() {
        let mut announcing = Announcing::default();
        announcing.gone("a");
        announcing.changed("a", written(1));
        assert_eq!(turns(&mut announcing), ["a"]);
        announcing.said("a", written(1));
        assert!(!announcing.is_gone("a"));
        announcing.again_of_those_gone();
        assert_eq!(turns(&mut announcing), [] as [&str; 0]);
    }

    #[test]
    fn a_job_let_go_of_has_no_turn_left() {
        let mut announcing = Announcing::default();
        announcing.changed("a", written(2));
        announcing.changed("b", written(1));
        announcing.forget("a", Some(&written(2)));
        // What was being said of it as it went.
        announcing.said("a", written(2));
        assert_eq!(turns(&mut announcing), ["b"]);
        assert!(announcing.known.contains_key("b") && announcing.known.len() == 1);
    }

    /// Its end was said, and it was written more often than it is now.
    #[test]
    fn a_job_made_again_is_said_as_it_stands_and_as_any_other() {
        let mut announcing = Announcing::default();
        announcing.changed("a", written(7));
        assert_eq!(turns(&mut announcing), ["a"]);
        announcing.said("a", written(7));

        announcing.changed("a", made_again());
        assert_eq!(turns(&mut announcing), ["a"]);
        announcing.said("a", made_again());
        assert_eq!(announcing.version_of("a"), Some(made_again()));
        announcing.delivered("a", made_again());
        assert_eq!(turns(&mut announcing), [] as [&str; 0]);
    }

    /// It is made while that is being said.
    #[test]
    fn a_job_made_again_keeps_its_turn_as_the_one_before_is_said_to_be_gone() {
        for last in [None, Some(written(7))] {
            let mut announcing = Announcing::default();
            if let Some(last) = &last {
                announcing.changed("a", last.clone());
            }
            announcing.gone("a");
            assert_eq!(turns(&mut announcing), ["a"]);
            assert_eq!(announcing.version_of("a"), last);
            announcing.changed("a", made_again());
            announcing.forget("a", last.as_ref());
            assert!(!announcing.is_gone("a"));
            assert_eq!(turns(&mut announcing), ["a"]);
        }
    }

    #[test]
    fn nothing_is_kept_of_a_job_that_was_never_there() {
        let mut announcing = Announcing::default();
        announcing.again("a");
        announcing.gone("a");
        let last = announcing.version_of("a");
        announcing.forget("a", last.as_ref());
        assert!(announcing.known.is_empty() && announcing.gone.is_empty());
        assert_eq!(turns(&mut announcing), [] as [&str; 0]);
    }
}
