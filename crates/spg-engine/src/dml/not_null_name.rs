//! PG's full 23502 message names the relation, which the storage error
//! cannot carry: the DML entry points wrap their results through this.

use crate::EngineError;

pub(super) fn enrich_not_null(e: EngineError, table: &str) -> EngineError {
    match e {
        EngineError::Storage(spg_storage::StorageError::NullInNotNull { column }) => {
            EngineError::Unsupported(alloc::format!(
                "null value in column \"{column}\" of relation \"{rel}\" \
                 violates not-null constraint",
                rel = spg_sql::namespace::relname(table)
            ))
        }
        other => other,
    }
    .on_table(table)
}
