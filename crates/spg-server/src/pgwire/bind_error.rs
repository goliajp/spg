//! Why a Bind is refused.

use spg_engine::EngineError;

/// Why a Bind is refused: the message is malformed, or a parameter's value
/// is not one of its type.
pub(super) enum BindError {
    Protocol(String),
    Value(EngineError),
}

impl From<String> for BindError {
    fn from(msg: String) -> Self {
        Self::Protocol(msg)
    }
}

impl From<&str> for BindError {
    fn from(msg: &str) -> Self {
        Self::Protocol(String::from(msg))
    }
}

impl BindError {
    /// Bind of a statement name nothing holds: 26000, as PG 18.6 answers.
    pub(super) fn no_statement(name: &str) -> Self {
        Self::Value(EngineError::Unsupported(format!(
            "prepared statement \"{name}\" does not exist"
        )))
    }
}
