//! The id of a resource that is named by what it is for, so that whoever asks
//! for it, and however often, there is one (ARCHIVIST.md § Resources,
//! § Conversations).

use sha2::{Digest, Sha256};
use xynolog::types::{JobId, ResourceId};

/// The id of the resource that `names` name: the first half of the digits of
/// the SHA-256 of them, as a compact JSON array.
pub fn resource_named_by<const N: usize>(names: [&str; N]) -> ResourceId {
    let named = serde_json::to_vec(names.as_slice()).expect("strings serialize");
    let digits: String = Sha256::digest(named)[..16]
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    ResourceId::new(digits).expect("32 hexadecimal digits are a ResourceId")
}

/// The id of the resource a job makes, whoever makes it and in whichever
/// attempt.
pub fn resource_of_job(id: &JobId) -> ResourceId {
    resource_named_by([id.as_str()])
}
