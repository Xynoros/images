//! What the Steward does about one resource's text, held to Protocol's
//! `specs/src/steward/look-cases.json`: every case.

use crate::support::{class, protocol, rules, time};
use std::collections::BTreeMap;
use std::convert::Infallible;
use xynolog::media_types::MEDIA_TYPES;
use xynolog::testing::as_id;
use xynolog::types::{JobId, ResourceId};
use xynolog_protocol_data::{
    StewardLookCasesAbout as About, StewardLookCasesCasesItem as Case,
    StewardLookCasesDoes as Stated, StewardLookCasesEvent as Event,
    StewardLookCasesStatus as Status, steward_look_cases,
};
use xynolog_steward::job_id::job_id;
use xynolog_steward::jobs::{End, HeldJob, Jobs, State, Until};
use xynolog_steward::look::{Does, Made, Stands, Told, What, does};
use xynolog_steward::rules::{Content, Facts, Rule};

const THESE: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const OTHERS: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

fn resource_id() -> ResourceId {
    as_id("res-1")
}

/// Each job a case names, by its id: the rule's for these bytes and for the
/// earlier ones, the job that made the resource, and somebody's.
fn named(rule: &str) -> BTreeMap<String, JobId> {
    let made = |digit: &str| as_id(&format!("job-{}", digit.repeat(32)));
    let of_the_rule = |prefix: &'static str, checksum: &'static str| {
        (1..=9).map(move |number| {
            (
                format!("{prefix}rule-{number}"),
                job_id(rule, &resource_id(), checksum, number),
            )
        })
    };
    of_the_rule("", THESE)
        .chain(of_the_rule("earlier-", OTHERS))
        .chain([
            ("maker".to_owned(), made("1")),
            ("earlier-maker".to_owned(), made("2")),
            ("person".to_owned(), made("3")),
        ])
        .collect()
}

fn checksum(about: Option<About>) -> Option<String> {
    about.map(|about| match about {
        About::These => THESE.to_owned(),
        About::Others => OTHERS.to_owned(),
    })
}

fn facts(case: &Case) -> Option<Facts> {
    let resource = case.resource.as_ref()?;
    let row = MEDIA_TYPES
        .iter()
        .find(|row| row.text_source.as_str() == resource.text_source)
        .unwrap_or_else(|| panic!("{}: no type's text is {}", case.why, resource.text_source));
    Some(Facts {
        resource_id: resource_id(),
        archived: resource.archived,
        display: Some(Content::new(row.media_type, THESE)),
        texts: resource
            .text
            .then(|| THESE.to_owned())
            .into_iter()
            .collect(),
    })
}

fn queue(case: &Case, named: &BTreeMap<String, JobId>) -> Jobs {
    let mut jobs = Jobs::default();
    for item in &case.queue {
        let ended = |how| State::Ended {
            at: time(item.completed_at.as_deref().expect("when it ended")),
            how,
        };
        let state = match item.status {
            Status::Pending => State::Pending,
            Status::Running => State::Running {
                by_hand: item.by_hand.is_some(),
                stop_asked: item.stop_asked.is_some(),
            },
            Status::Complete => ended(End::Completed {
                content_checksum: checksum(item.about),
            }),
            Status::Failed => ended(End::Failed(item.failure_class.map(|c| class(c.as_str())))),
            Status::Cancelled => ended(End::Cancelled),
        };
        jobs.take(HeldJob {
            id: named[&item.job].clone(),
            revision: 1,
            resource_id: resource_id(),
            rule: item.job.contains("rule-").then(|| case.rule.clone()),
            is_mark: false,
            by_name: item.by_name.is_some(),
            state,
        });
    }
    jobs
}

fn log(case: &Case, named: &BTreeMap<String, JobId>) -> Vec<Told> {
    let told = case.log.iter().zip(1..).map(|(item, sequence)| {
        let ended = |how| What::Ended {
            at: time(&item.at),
            how,
        };
        Told {
            job_id: named[&item.job].clone(),
            sequence,
            what: match item.event {
                Event::JobAssigned => What::Assigned,
                Event::JobCompleted => ended(End::Completed {
                    content_checksum: checksum(item.about),
                }),
                Event::JobReleased => What::PutBack,
                Event::JobFailed if item.will_retry == Some(true) => What::PutBack,
                Event::JobFailed => {
                    ended(End::Failed(item.failure_class.map(|c| class(c.as_str()))))
                }
                Event::JobCancelled => ended(End::Cancelled),
            },
        }
    });
    // Each type of event is a read of its own, so they come in no order.
    let mut told: Vec<Told> = told.collect();
    told.reverse();
    told
}

/// The job that made the resource, where the case has it in the queue.
fn made(case: &Case, named: &BTreeMap<String, JobId>) -> Option<Made> {
    let by = |job: &str, checksum: &str| {
        case.queue.iter().any(|item| item.job == job).then(|| Made {
            by: named[job].clone(),
            checksum: checksum.to_owned(),
        })
    };
    by("maker", THESE).or_else(|| by("earlier-maker", OTHERS))
}

fn done(case: &Case, rule: &Rule, now: &str) -> Option<Does> {
    let facts = facts(case)?;
    let content = rule.lacks(&facts)?;
    let named = named(&case.rule);
    let (jobs, log) = (queue(case, &named), log(case, &named));
    if let Some(waits) = made(case, &named).and_then(|made| made.waited_for(content, &jobs)) {
        return Some(waits);
    }
    let Ok(does) = does(
        rule,
        time(now),
        |number| job_id(&rule.name, &facts.resource_id, &content.checksum, number),
        |id| {
            Ok::<_, Infallible>(match jobs.get(id) {
                Some(job) => Some(Stands::held(job, &content.checksum)),
                None => Stands::told(&log, id, &content.checksum),
            })
        },
    );
    Some(does)
}

#[test]
fn it_does_about_a_resources_text_what_the_table_says() {
    let table = steward_look_cases(&protocol()).expect("the table reads as its type");
    assert!(
        table.cases.len() >= 54,
        "the table has fewer cases than it did"
    );
    let rules = rules();
    for case in &table.cases {
        let rule = rules
            .iter()
            .find(|rule| rule.name == case.rule)
            .unwrap_or_else(|| panic!("{}: no rule is named {}", case.why, case.rule));
        let named = named(&case.rule);
        let expected = match &case.does {
            Stated::Nothing(_) => None,
            Stated::Waits(stated) => Some(Does::Waits {
                job: named[&stated.waits].clone(),
                until: if stated.waits.contains("rule-") {
                    Until::Over
                } else {
                    Until::NotOpen
                },
            }),
            Stated::Asks(stated) => Some(Does::Asks {
                id: named[&stated.asks].clone(),
                number: stated.asks["rule-".len()..].parse().expect("its number"),
                before: None,
            }),
            Stated::Later(stated) => Some(Does::Later(named[&stated.later].clone())),
            Stated::GivesUp(stated) => Some(Does::GivesUp(named[&stated.gives_up].clone())),
        };
        let found = done(case, rule, &table.now).map(|does| match does {
            // How the one before stands is for the log to say, and no case's.
            Does::Asks { id, number, .. } => Does::Asks {
                id,
                number,
                before: None,
            },
            other => other,
        });
        assert_eq!(found, expected, "{}", case.why);
    }
}
