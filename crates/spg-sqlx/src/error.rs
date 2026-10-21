//! SPG engine errors as sqlx errors: the message, SQLSTATE, constraint and
//! table a PostgreSQL server would send, so code written against
//! `sqlx::Postgres` (`is_unique_violation()`, `code()`) reads them alike.

use std::borrow::Cow;

use sqlx_core::error::{DatabaseError, Error, ErrorKind};

use spg_embedded::EngineError;
use spg_engine::error_fields::WireError;

#[derive(Debug)]
pub(crate) struct SpgDatabaseError {
    wire: WireError,
}

impl std::fmt::Display for SpgDatabaseError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.wire.message)
    }
}

impl std::error::Error for SpgDatabaseError {}

impl DatabaseError for SpgDatabaseError {
    fn message(&self) -> &str {
        &self.wire.message
    }

    fn code(&self) -> Option<Cow<'_, str>> {
        Some(Cow::Borrowed(&self.wire.sqlstate))
    }

    fn constraint(&self) -> Option<&str> {
        self.wire.fields.constraint.as_deref()
    }

    fn table(&self) -> Option<&str> {
        self.wire.fields.table.as_deref()
    }

    fn as_error(&self) -> &(dyn std::error::Error + Send + Sync + 'static) {
        self
    }

    fn as_error_mut(&mut self) -> &mut (dyn std::error::Error + Send + Sync + 'static) {
        self
    }

    fn into_error(self: Box<Self>) -> Box<dyn std::error::Error + Send + Sync + 'static> {
        self
    }

    // the classes sqlx-postgres maps
    fn kind(&self) -> ErrorKind {
        match self.wire.sqlstate.as_str() {
            "23505" => ErrorKind::UniqueViolation,
            "23503" => ErrorKind::ForeignKeyViolation,
            "23502" => ErrorKind::NotNullViolation,
            "23514" => ErrorKind::CheckViolation,
            _ => ErrorKind::Other,
        }
    }
}

pub(crate) fn engine_to_sqlx(e: EngineError) -> Error {
    Error::Database(Box::new(SpgDatabaseError {
        wire: WireError::of(&e),
    }))
}
