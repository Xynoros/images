//! Why a request is refused, as its failure says it.

use xynolog::types::CommandErrorCode;

/// A request refused: its message, and a code when the reason has one.
#[derive(Debug, Clone, PartialEq)]
pub struct Refusal {
    pub message: String,
    pub code: Option<CommandErrorCode>,
}

impl Refusal {
    pub fn new(message: impl Into<String>) -> Refusal {
        Refusal {
            message: message.into(),
            code: None,
        }
    }

    pub fn coded(message: impl Into<String>, code: CommandErrorCode) -> Refusal {
        Refusal {
            message: message.into(),
            code: Some(code),
        }
    }
}
