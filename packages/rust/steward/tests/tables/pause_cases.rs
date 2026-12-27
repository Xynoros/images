//! How much each rule asks for by the jobs the queue has, held to Protocol's
//! `specs/src/steward/pause-cases.json`: every case.

use crate::support::{class, protocol, time};
use xynolog::testing::as_id;
use xynolog_protocol_data::{
    StewardPauseCasesAsksFor as Stated, StewardPauseCasesQueueItem as Item,
    StewardPauseCasesStatus as Status, steward_pause_cases,
};
use xynolog_steward::jobs::{AsksFor, End, HeldJob, Jobs, State};
use xynolog_steward::rules::Rules;

fn held(number: usize, item: &Item) -> HeldJob {
    let ended = |how| State::Ended {
        at: time(item.completed_at.as_deref().expect("when it ended")),
        how,
    };
    HeldJob {
        id: as_id(&format!("job-{number:032x}")),
        revision: 1,
        resource_id: as_id(&format!("res-{number}")),
        rule: item.rule.clone(),
        is_mark: false,
        by_name: false,
        state: match item.status {
            Status::Pending => State::Pending,
            Status::Running => State::Running {
                by_hand: false,
                stop_asked: item.stop_asked.is_some(),
            },
            Status::Complete => ended(End::Completed {
                content_checksum: None,
            }),
            Status::Failed => ended(End::Failed(item.failure_class.map(|c| class(c.as_str())))),
            Status::Cancelled => ended(End::Cancelled),
        },
    }
}

#[test]
fn each_rule_asks_for_as_much_as_the_table_says() {
    let table = steward_pause_cases(&protocol()).expect("the table reads as its type");
    assert!(!table.cases.is_empty(), "the table states no case");
    let after = Rules::stated()
        .expect("the rules are read")
        .pause_after_count;
    for case in &table.cases {
        let mut jobs = Jobs::default();
        for (number, item) in case.queue.iter().enumerate() {
            // As it was asked for, and then as it stands: what it was is gone.
            let job = held(number, item);
            jobs.take(HeldJob {
                state: State::Pending,
                revision: 0,
                ..job.clone()
            });
            jobs.take(job);
        }
        for rule in &case.rules {
            let expected = match rule.asks_for {
                Stated::Everything => AsksFor::Everything,
                Stated::One => AsksFor::One,
                Stated::Nothing => AsksFor::Nothing,
            };
            let found = jobs.asks_for(&rule.rule, after);
            assert_eq!(found, expected, "{}: {}", case.why, rule.rule);
        }
    }
}

#[test]
fn a_rule_goes_on_once_the_queue_has_let_go_of_the_jobs_that_failed() {
    let table = steward_pause_cases(&protocol()).expect("the table reads as its type");
    let after = Rules::stated()
        .expect("the rules are read")
        .pause_after_count;
    let failed = table
        .cases
        .iter()
        .find(|case| case.rules.iter().any(|rule| rule.asks_for == Stated::One))
        .expect("a case of a rule that pauses");
    let rule = failed.queue[0].rule.as_deref().expect("whose it is");
    let mut jobs = Jobs::default();
    let held: Vec<_> = (0..)
        .zip(&failed.queue)
        .map(|(n, item)| held(n, item))
        .collect();
    held.iter().for_each(|job| assert!(jobs.take(job.clone())));
    assert_eq!(jobs.asks_for(rule, after), AsksFor::One);
    assert!(jobs.let_go_of(&held[0].id));
    assert_eq!(jobs.asks_for(rule, after), AsksFor::Everything);
}
