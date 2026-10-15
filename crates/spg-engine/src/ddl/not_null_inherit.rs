//! A NOT NULL constraint's `NO INHERIT`: a column's constraint is either
//! passed to child tables or kept by its own table, and adding it again
//! the other way round is refused, as on PostgreSQL 18.6.

use crate::{Engine, EngineError};

fn partitioned() -> EngineError {
    EngineError::Unsupported(alloc::string::String::from(
        "not-null constraints on partitioned tables cannot be NO INHERIT",
    ))
}

/// A partitioned table's NOT NULL is its partitions' too: never NO INHERIT.
pub(super) fn refuse_partitioned_no_inherit(
    stmt: &spg_sql::ast::CreateTableStatement,
) -> Result<(), EngineError> {
    let no_inherit = stmt
        .columns
        .iter()
        .any(|c| c.constraint_names.not_null_no_inherit);
    if stmt.partition_by.is_some() && no_inherit {
        return Err(partitioned());
    }
    Ok(())
}

impl Engine {
    /// Refuse `ADD … NOT NULL col [NO INHERIT]` that would change whether a
    /// NOT NULL `col` already has is inherited.
    pub(super) fn refuse_not_null_inherit_change(
        &self,
        tbl: &str,
        column: &str,
        no_inherit: bool,
    ) -> Result<(), EngineError> {
        let cat = self.active_catalog();
        let Some(t) = cat.get(tbl) else {
            return Ok(());
        };
        if no_inherit && t.schema().partitioned_as().is_some() {
            return Err(partitioned());
        }
        let Some(col) = t
            .schema()
            .columns
            .iter()
            .find(|c| c.name.eq_ignore_ascii_case(column))
        else {
            return Ok(());
        };
        if col.nullable || col.not_null_no_inherit == no_inherit {
            return Ok(());
        }
        let name = super::inherited_columns::not_null_conname(cat, t, col);
        Err(EngineError::Unsupported(alloc::format!(
            "cannot change NO INHERIT status of NOT NULL constraint \"{name}\" on relation \"{}\"\n\
             HINT:  You might need to make the existing constraint inheritable using ALTER TABLE ... ALTER CONSTRAINT ... INHERIT.",
            spg_sql::namespace::relname(tbl)
        )))
    }
}
