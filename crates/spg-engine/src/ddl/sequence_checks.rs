//! What PostgreSQL checks of a sequence's options: the column it is owned
//! by (`OWNED BY table.column`), and its bounds.

use alloc::string::String;

use spg_sql::ast::SequenceOwnedBy;
use spg_storage::StorageError;

use crate::{Engine, EngineError};

impl Engine {
    /// `OWNED BY table.column` as PostgreSQL checks it: the table and its
    /// column exist, in the sequence's own schema.
    pub(crate) fn check_owned_by(
        &self,
        seq: &str,
        owned_by: Option<&SequenceOwnedBy>,
    ) -> Result<(), EngineError> {
        let Some(SequenceOwnedBy::Column { table, column }) = owned_by else {
            return Ok(());
        };
        let Some(t) = self.active_catalog().get(table) else {
            return Err(EngineError::Storage(StorageError::TableNotFound {
                name: table.clone(),
            }));
        };
        let schema = spg_sql::namespace::schema_of;
        if schema(seq) != schema(&t.schema().name) {
            return Err(EngineError::Unsupported(String::from(
                "sequence must be in same schema as table it is linked to",
            )));
        }
        if !t.schema().columns.iter().any(|c| c.name == *column) {
            return Err(EngineError::Unsupported(alloc::format!(
                "column \"{column}\" of relation \"{}\" does not exist",
                spg_sql::namespace::bare_of(table)
            )));
        }
        Ok(())
    }
}

/// MINVALUE below MAXVALUE, as `CREATE SEQUENCE` and `ALTER SEQUENCE` require.
pub(crate) fn check_bounds(min: i64, max: i64) -> Result<(), EngineError> {
    if min < max {
        return Ok(());
    }
    Err(EngineError::Raised {
        sqlstate: alloc::borrow::Cow::Borrowed("22023"),
        message: alloc::format!("MINVALUE ({min}) must be less than MAXVALUE ({max})"),
    })
}
