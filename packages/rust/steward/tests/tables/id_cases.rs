//! The id of a job a rule asks for, held to Protocol's
//! `specs/src/steward/id-cases.json`: every case.

use crate::support::protocol;
use xynolog::testing::as_id;
use xynolog_protocol_data::steward_id_cases;
use xynolog_steward::job_id::job_id;

#[test]
fn a_job_has_the_id_the_table_derives() {
    let table = steward_id_cases(&protocol()).expect("the table reads as its type");
    assert!(!table.cases.is_empty(), "the table states no case");
    for case in table.cases {
        let number = u64::try_from(case.number).expect("a number of a job");
        let id = job_id(
            &case.rule,
            &as_id(&case.resource_id),
            &case.checksum,
            number,
        );
        assert_eq!(id.as_str(), case.id, "{}", case.why);
    }
}
