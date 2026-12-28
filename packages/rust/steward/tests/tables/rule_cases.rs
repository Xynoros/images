//! What a record lacks by each rule, held to Protocol's
//! `specs/src/steward/rule-cases.json`: every case, by every rule at once.

use crate::support::{rule_cases, rules, stated};
use serde_json::{Value, json};
use std::collections::BTreeSet;
use xynolog::media_types::MEDIA_TYPES;
use xynolog::media_types::TextSource;
use xynolog::service_tables::steward_words;
use xynolog::testing::as_id;
use xynolog::types::{ResourceId, StewardRulesRulesItem};
use xynolog_protocol_data::StewardRuleCasesRecordItem;
use xynolog_steward::rules::{Content, Facts, Rule, Rules, job_for};

fn facts(stated: &StewardRuleCasesRecordItem) -> Facts {
    Facts {
        resource_id: as_id(&stated.resource_id),
        archived: stated.archived,
        display: stated
            .display
            .as_ref()
            .map(|display| Content::new(&display.media_type, &display.checksum)),
        texts: stated.texts.iter().cloned().collect(),
    }
}

/// What `rules` lack in the record, each as the table states one.
fn lacking(rules: &[Rule], record: &[StewardRuleCasesRecordItem]) -> BTreeSet<String> {
    let mut found = BTreeSet::new();
    for rule in rules {
        for resource in record {
            let facts = facts(resource);
            let Some(content) = rule.lacks(&facts) else {
                continue;
            };
            let job = job_for(&facts.resource_id, content).expect("a job for what is lacking");
            found.insert(shown(
                &rule.name,
                &resource.creator,
                &content.checksum,
                &serde_json::to_value(job).expect("a job writes as JSON"),
            ));
        }
    }
    found
}

fn shown(rule: &str, requester: &str, checksum: &str, job: &Value) -> String {
    json!([rule, requester, checksum, job]).to_string()
}

#[test]
fn a_record_lacks_by_the_rules_the_jobs_the_table_says() {
    let table = rule_cases();
    assert!(!table.cases.is_empty(), "the table states no case");
    let rules = rules();
    for case in &table.cases {
        let expected: BTreeSet<String> = case
            .lacks
            .iter()
            .map(|lack| {
                shown(
                    &lack.rule,
                    &lack.requester,
                    &lack.content_checksum,
                    &lack.job,
                )
            })
            .collect();
        assert_eq!(lacking(&rules, &case.record), expected, "{}", case.why);
    }
}

/// The rule of the table, changed.
fn changed(change: impl FnOnce(&mut StewardRulesRulesItem)) -> Result<Rule, String> {
    let mut rule = stated().remove(0);
    change(&mut rule);
    let words = steward_words().expect("the SDK holds the table of the words");
    Rule::read(&rule, &words).map_err(|unread| unread.to_string())
}

#[test]
fn the_rules_protocol_states_are_read() {
    let read = Rules::stated().expect("each rule can be carried out");
    assert!(!read.rules.is_empty(), "the table states no rule");
    assert!(read.pause_after_count > 0);
}

#[test]
fn a_rule_about_two_resources_at_once_is_refused() {
    let refusal = changed(|rule| {
        let mut other = rule.r#where[0].clone();
        other.of = vec!["s".to_owned()];
        rule.r#where.push(other);
    })
    .expect_err("one look is at one resource");
    assert!(refusal.contains("resource-text"), "{refusal}");
}

#[test]
fn a_rule_whose_content_is_no_displays_is_refused() {
    changed(|rule| rule.r#where.retain(|part| part.of.len() == 1))
        .expect_err("nothing says whose the content is");
}

#[test]
fn a_rule_that_says_a_content_only_where_it_must_not_be_is_refused() {
    changed(|rule| {
        for part in &mut rule.r#where {
            if part.of.len() == 2 {
                part.not = Some(Default::default());
            }
        }
    })
    .expect_err("nothing says whose the content is");
}

#[test]
fn a_job_can_be_asked_for_of_every_type_whose_text_is_derived_and_of_no_other() {
    let id: ResourceId = as_id("res-1");
    for row in MEDIA_TYPES {
        let job = job_for(&id, &Content::new(row.media_type, "a checksum"));
        assert_eq!(
            job.is_some(),
            row.text_source == TextSource::Derived,
            "{}",
            row.media_type
        );
    }
}
