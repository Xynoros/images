//! The id of a job a rule asks for (STEWARD.md § The id of a job): derived
//! from what is asked for, so that two asks for one thing meet in the queue.

use sha2::{Digest, Sha256};
use xynolog::types::{JobId, ResourceId};

/// The id of the `number`th job by `rule` for the text of `resource_id`'s
/// bytes of `checksum`, as protocol/specs/src/steward/id-cases.json has it.
pub fn job_id(rule: &str, resource_id: &ResourceId, checksum: &str, number: u64) -> JobId {
    let asked_for = format!("{rule}\n{resource_id}\n{checksum}\n{number}");
    let digest = Sha256::digest(asked_for.as_bytes());
    let digits: String = digest[..16]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    JobId::new(format!("job-{digits}")).expect("a digest's digits make a job's id")
}
