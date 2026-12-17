//! A MySQL all-zero date met while a row is written: the statement's
//! error, carried through the encoders' `io::Error`.

use spg_engine::EngineError;
use spg_storage::{ColumnSchema, Value};

#[derive(Debug)]
struct Refused(EngineError);

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}

impl std::error::Error for Refused {}

/// Refuse a cell that is or holds an all-zero date.
pub(super) fn check(v: &Value<'_>, col: Option<&ColumnSchema>) -> std::io::Result<()> {
    spg_engine::zero_refusal::check_cell(v, col).map_err(|e| std::io::Error::other(Refused(e)))
}

/// What a failure to write a row is to the statement that sent it.
pub(super) fn row_error(e: std::io::Error) -> EngineError {
    match e.downcast::<Refused>() {
        Ok(Refused(refused)) => refused,
        Err(e) => EngineError::Unsupported(e.to_string()),
    }
}
