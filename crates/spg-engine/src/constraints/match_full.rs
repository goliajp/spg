use alloc::boxed::Box;
use alloc::format;
use alloc::string::String;

use spg_storage::{Catalog, ForeignKeyConstraint, StorageError};

use crate::EngineError;

pub(super) fn mixed_null_key(
    catalog: &Catalog,
    child_table: &str,
    fk: &ForeignKeyConstraint,
    mysql: bool,
) -> EngineError {
    const DETAIL: &str = "MATCH FULL does not allow mixing of null and nonnull key values.";
    if mysql {
        return EngineError::Unsupported(
            "insert or update violates foreign key constraint: MATCH FULL \
             does not allow mixing of null and nonnull key values"
                .into(),
        );
    }
    let Some(child) = catalog.get(child_table) else {
        return EngineError::Storage(StorageError::TableNotFound {
            name: String::from(child_table),
        });
    };
    let table = &child.schema().name;
    let name = spg_sql::namespace::relname(table);
    let constraint = crate::system_catalog::pg_fk_conname(child, fk, table);
    let mut message = format!(
        "insert or update on table \"{name}\" violates foreign key constraint \"{constraint}\""
    );
    crate::error_fields::write_named(&mut message, b'n', &constraint);
    message.push_str("\nDETAIL:  ");
    message.push_str(DETAIL);
    EngineError::OnTable {
        table: table.clone(),
        inner: Box::new(EngineError::Raised {
            sqlstate: "23503".into(),
            message,
        }),
    }
}
