//! What the tests of Protocol's tables share.

use std::path::{Path, PathBuf};

use jiff::Timestamp;
use serde_json::Value;
use xynolog::read_as;
use xynolog::service_tables::{steward_rules, steward_words};
use xynolog::types::{FailureClass, StewardRulesRulesItem};
use xynolog_protocol_data::{StewardRuleCases, steward_rule_cases};
use xynolog_steward::rules::Rule;

pub fn protocol() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../protocol")
}

pub fn rule_cases() -> StewardRuleCases {
    steward_rule_cases(&protocol()).expect("the table of the rules' cases reads as its type")
}

/// Protocol's rules, and the one that is nobody's beside them.
pub fn stated() -> Vec<StewardRulesRulesItem> {
    let own = rule_cases().rules.into_iter().map(|rule| {
        let stated: Value = serde_json::to_value(rule).expect("a rule writes as JSON");
        serde_json::from_value(stated).expect("a rule of the cases is one as the table has it")
    });
    let table = steward_rules().expect("the SDK holds the table of the rules");
    table.rules.into_iter().chain(own).collect()
}

pub fn rules() -> Vec<Rule> {
    let words = steward_words().expect("the SDK holds the table of the words");
    stated()
        .iter()
        .map(|rule| Rule::read(rule, &words).unwrap_or_else(|unread| panic!("{unread}")))
        .collect()
}

pub fn time(stated: &str) -> Timestamp {
    stated
        .parse()
        .unwrap_or_else(|error| panic!("{stated} is no time: {error}"))
}

/// A failure's class, as each case table spells it.
pub fn class(spelled: &str) -> FailureClass {
    read_as(Value::String(spelled.to_owned())).expect("a class the wire has")
}
