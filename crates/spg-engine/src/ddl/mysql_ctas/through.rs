//! The column a name makes in a MySQL table created from a SELECT when a
//! derived table, a WITH query or a view passes it on.

use spg_sql::ast::{ColumnName, SelectStatement};
use spg_storage::ColumnSchema;

use crate::EngineError;
use crate::mysql_derived::{Source, trace};
use crate::mysql_origins::Ctx;

/// The stored column `name` of `select` reads, through any derived table,
/// WITH query or view.
pub(super) fn stored<'a>(
    name: &ColumnName,
    select: &SelectStatement,
    cx: &Ctx<'a>,
) -> Option<&'a ColumnSchema> {
    match trace(name, select, cx, 0)?.source {
        Source::Stored(column) => Some(column),
        _ => None,
    }
}

/// Gives `column` the definition MySQL makes for `name`, when a FROM item of
/// `select` passes it on from a stored table or an expression. `false` when
/// `name` is a stored table's own, or is not known here.
pub(super) fn passed_on(
    name: &ColumnName,
    select: &SelectStatement,
    cx: &Ctx<'_>,
    column: &mut ColumnSchema,
) -> Result<bool, EngineError> {
    let Some(traced) = trace(name, select, cx, 0) else {
        return Ok(false);
    };
    let Some(body) = traced.through else {
        return Ok(false);
    };
    match traced.source {
        Source::Stored(original) => {
            super::copied(column, original, original.nullable || traced.padded);
            if !materialized(&body) {
                merged_default(column, original)?;
            }
        }
        Source::Computed(found) => {
            let (expr, inner) = *found;
            let scope = crate::mysql_derived::source_columns(&inner, cx);
            super::computed(&expr, &inner, &scope, cx, true, column)?;
            if traced.padded {
                column.nullable = true;
                if !materialized(&body) {
                    column.default = None;
                }
            }
        }
        Source::Union(branches) => {
            let name = core::mem::take(&mut column.name);
            match super::union::column(&name, &branches, cx)? {
                Some(made) => *column = made,
                None => column.name = name,
            }
            column.nullable |= traced.padded;
        }
        Source::Unknown => return Ok(false),
    }
    Ok(true)
}

/// Whether MySQL runs `body` into a temporary table, whose columns keep the
/// defaults of those they are read from, rather than merging it.
fn materialized(body: &SelectStatement) -> bool {
    body.from.is_none()
        || body.distinct
        || body.limit.is_some()
        || body.offset.is_some()
        || body.group_by.is_some()
        || body.having.is_some()
        || crate::window::select_has_window(body)
        || crate::aggregate::uses_aggregate(body)
}

/// A column of a merged body keeps no default of its own: a NOT NULL one
/// whose source has a default gets its type's zero, any other none.
fn merged_default(column: &mut ColumnSchema, original: &ColumnSchema) -> Result<(), EngineError> {
    let had =
        original.default.is_some() || original.runtime_default.is_some() || original.auto_increment;
    column.default = None;
    column.default_text = None;
    column.runtime_default = None;
    column.on_update_runtime = None;
    if had {
        column.default = super::implicit_default(column)?;
    }
    Ok(())
}
