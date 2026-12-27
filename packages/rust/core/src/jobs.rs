//! What a job's own messages say of it, as every service reads them.

use xynolog::types::{JobYield, YieldJobResult};

/// What the result of a `yield` job says was yielded. A job that declined yielded
/// nothing, whichever it was to be.
pub fn yielded(result: &YieldJobResult) -> Option<JobYield> {
    match result {
        YieldJobResult::YieldJobDone(_) => Some(JobYield::Resource),
        YieldJobResult::AnchoredTextJobDone(_) => Some(JobYield::AnchoredText),
        YieldJobResult::JobDeclined(_) => None,
    }
}
