use spg_storage::{ColumnSchema, DataType, Table};

use crate::{Engine, EngineError};

fn unsupported() -> EngineError {
    EngineError::Unsupported("ALGORITHM=COPY is not supported for this MODIFY COLUMN".into())
}

impl Engine {
    pub(super) fn require_copy_table(&self, table: &Table) -> Result<(), EngineError> {
        let schema = table.schema();
        if !self.sess().speaks_mysql
            || schema.partition_role.is_some()
            || !schema.foreign_keys.is_empty()
            || !schema.checks.is_empty()
            || schema
                .columns
                .iter()
                .any(|c| c.generated_stored_expr.is_some())
            || crate::partition::has_inheritance_children(self.active_catalog(), &schema.name)
            || !self.referencing_foreign_keys(&schema.name).is_empty()
        {
            return Err(unsupported());
        }
        Ok(())
    }
}

fn signed_integer(col: &ColumnSchema) -> Option<&'static str> {
    if col.is_unsigned
        || col.user_domain_type.is_some()
        || !matches!(
            col.ty,
            DataType::SmallInt | DataType::Int | DataType::BigInt
        )
    {
        return None;
    }
    crate::show::mysql_int_base_name(col.ty, col.mysql_int_width)
}

pub(super) fn require_copy_column(
    old: &ColumnSchema,
    new: &ColumnSchema,
    plain: bool,
    varchar_growth: bool,
) -> Result<(), EngineError> {
    let integer_change = matches!((signed_integer(old), signed_integer(new)),
        (Some(before), Some(after)) if before != after);
    let literal_defaults = [old, new].into_iter().all(|c| {
        c.runtime_default.is_none() && !c.mysql.as_ref().is_some_and(|meta| meta.expr_default)
    });
    if plain
        && literal_defaults
        && !old.auto_increment
        && !new.auto_increment
        && new.generated_stored_expr.is_none()
        && (varchar_growth || integer_change)
    {
        return Ok(());
    }
    Err(unsupported())
}
