//! A HASH partition key's values and which child holds them.

use alloc::vec::Vec;

use spg_sql::ast::Expr;
use spg_storage::{Catalog, PartitionRole, Value};

use super::{children_of_parent, keyed, pg_hash};
use crate::EngineError;

/// Whether a HASH child holds a row whose key columns, in key order, are
/// `key`: by PostgreSQL's partition hash over all of them, or for a child
/// placed before it, by FNV-1a over the first, as its INSERT wrote it.
pub(crate) fn hash_child_holds(pg_placed: bool, modulus: u32, rem: u32, key: &[Value<'_>]) -> bool {
    let h = match key.first() {
        _ if pg_placed => pg_hash::row_hash(key),
        Some(first) => pg_hash::pg_compatible_hash(first),
        None => 0,
    };
    h % u64::from(modulus) == u64::from(rem)
}

/// The value a WHERE fixes `col` to by an equality, read as the column's
/// type; `None` for a timestamptz, whose literal reads in the session's
/// zone, which the equality's value was not read in.
pub(crate) fn key_value_of(col: &spg_storage::ColumnSchema, e: &Expr) -> Option<Value<'static>> {
    if col.ty == spg_storage::DataType::Timestamptz {
        return None;
    }
    let v = crate::select::extract_key_eq_value(e, &col.name)?;
    // a float compares as a float, and more than one exact number equals it
    if matches!(v, Value::Float(_) | Value::Real(_)) && !is_float(col.ty) {
        return None;
    }
    key_as_column(v, col, None).ok()
}

fn is_float(ty: spg_storage::DataType) -> bool {
    use spg_storage::DataType as D;
    matches!(ty, D::Float | D::Real)
}

/// A key value as its column holds it: text or a number given for another
/// type is read as that type, a timestamptz in the session's zone (`ctx`).
/// A MySQL session's all-zero date text is the zero value, which only places
/// the row: the partition the row lands in judges the text as written.
pub(crate) fn key_as_column(
    v: Value<'static>,
    col: &spg_storage::ColumnSchema,
    ctx: Option<&crate::eval::EvalContext<'_>>,
) -> Result<Value<'static>, EngineError> {
    use spg_storage::DataType as D;
    match (v, ctx) {
        (Value::Text(s), Some(ctx))
            if ctx.mysql_dialect
                && !crate::replay_mode::older_release()
                && matches!(col.ty, D::Date | D::Timestamp | D::Timestamptz)
                && crate::eval::mysql_dates::zero(&s).is_some() =>
        {
            Ok(match col.ty {
                D::Date => Value::ZeroDate,
                _ => Value::ZeroTimestamp,
            })
        }
        (Value::Text(s), Some(ctx)) if col.ty == D::Timestamptz => {
            let cast = Expr::Cast {
                expr: alloc::boxed::Box::new(Expr::Literal(spg_sql::ast::Literal::String(
                    s.into(),
                ))),
                target: spg_sql::ast::CastTarget::Timestamptz,
            };
            let row = spg_storage::Row::new(Vec::new());
            crate::eval::eval_expr(&cast, &row, ctx).map_err(EngineError::Eval)
        }
        (Value::Text(_), None) if col.ty == D::Timestamptz => Err(EngineError::Unsupported(
            "a timestamptz key read without a session".into(),
        )),
        (v, _) if !matches!(col.ty, D::Text | D::Varchar(_)) => {
            crate::conversions::coerce_value(v, col.ty, &col.name, 0)
        }
        (v, _) => Ok(v),
    }
}

/// Whether a partition of `role` holds a row whose key columns, in key order,
/// are `keys`; a DEFAULT one is asked of its siblings by the caller.
pub(crate) fn role_holds(role: &PartitionRole, keys: &[Value<'_>]) -> bool {
    match role {
        PartitionRole::Range { lower, upper, .. } => {
            super::range_bounds::range_holds(lower, upper, keys)
        }
        PartitionRole::List { values, .. } => values
            .iter()
            .any(|b| crate::partition::list_holds(b, &keys[0])),
        PartitionRole::Hash {
            modulus,
            remainder,
            pg_placed: true,
            ..
        } => hash_child_holds(true, *modulus, *remainder, keys),
        // placed by the constant each row was written with, which is not kept
        _ => true,
    }
}

/// PostgreSQL's 23514 for the first row written straight into the partition
/// `table` that its bound does not hold; a DEFAULT partition holds what no
/// sibling does. A row routed through the parent always fits.
pub(crate) fn refuse_misplaced_rows(
    cat: &Catalog,
    table: &str,
    rows: &[Vec<Value<'static>>],
) -> Result<(), EngineError> {
    let Some((t, role)) =
        keyed(cat, table).and_then(|t| Some((t, t.schema().partition_role.clone()?)))
    else {
        return Ok(());
    };
    let parent = match &role {
        PartitionRole::Range { parent_name, .. }
        | PartitionRole::List { parent_name, .. }
        | PartitionRole::Hash { parent_name, .. }
        | PartitionRole::Default { parent_name } => parent_name,
        _ => return Ok(()),
    };
    let positions = match keyed(cat, parent).and_then(|p| p.schema().partitioned_as()) {
        Some(PartitionRole::Parent {
            key_column_positions,
            ..
        }) => key_column_positions.clone(),
        _ => return Ok(()),
    };
    let positions = match super::attach_columns::reordered(cat, t) {
        Some(pc) => super::attach_columns::in_child(pc, &t.schema().columns, &positions),
        None => positions,
    };
    let siblings: Vec<PartitionRole> = (children_of_parent(cat, parent).iter())
        .filter(|c| **c != t.schema().name)
        .filter_map(|c| keyed(cat, c).and_then(|t| t.schema().partition_role.clone()))
        .collect();
    for row in rows {
        let keys: Vec<Value<'static>> = (positions.iter())
            .map(|p| row.get(*p).cloned().unwrap_or(Value::Null))
            .collect();
        let fits = match &role {
            PartitionRole::Default { .. } => !siblings
                .iter()
                .any(|s| !matches!(s, PartitionRole::Default { .. }) && role_holds(s, &keys)),
            role => role_holds(role, &keys),
        };
        if !fits {
            return Err(EngineError::Unsupported(alloc::format!(
                "new row for relation \"{}\" violates partition constraint DETAIL: Failing row \
                 contains ({}).",
                spg_sql::namespace::relname(table),
                crate::constraints::format_failing_row(row)
            )));
        }
    }
    Ok(())
}

/// A new HASH child of `parent`, placed as its siblings are.
pub(crate) fn hash_role(
    cat: &Catalog,
    parent: &str,
    modulus: u32,
    remainder: u32,
) -> PartitionRole {
    PartitionRole::Hash {
        parent_name: parent.into(),
        modulus,
        remainder,
        pg_placed: new_hash_child_pg_placed(cat, parent),
    }
}

/// Whether a new HASH child of `parent` is placed by PostgreSQL's hash: so
/// unless a sibling was placed the old way, which all of them must share.
pub(crate) fn new_hash_child_pg_placed(cat: &Catalog, parent: &str) -> bool {
    !children_of_parent(cat, parent).iter().any(|c| {
        let role = keyed(cat, c).and_then(|t| t.schema().partition_role.clone());
        matches!(
            role,
            Some(PartitionRole::Hash {
                pg_placed: false,
                ..
            })
        )
    })
}
