//! A HASH partition key's values and which child holds them.

use alloc::vec::Vec;

use spg_sql::ast::Expr;
use spg_storage::{Catalog, PartitionRole, Value};

use super::{children_of_parent, pg_hash};
use crate::EngineError;

/// Whether a HASH child holds a row whose key columns, in key order, are
/// `key`: by PostgreSQL's partition hash over all of them, or for a child
/// placed before it, by FNV-1a over the first.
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
    key_as_column(v, col, None).ok()
}

/// A key value as its column holds it: text given for another type is
/// read as that type, a timestamptz in the session's zone (`ctx`).
pub(crate) fn key_as_column(
    v: Value<'static>,
    col: &spg_storage::ColumnSchema,
    ctx: Option<&crate::eval::EvalContext<'_>>,
) -> Result<Value<'static>, EngineError> {
    use spg_storage::DataType as D;
    match (v, ctx) {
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
        (v @ Value::Text(_), _) if !matches!(col.ty, D::Text | D::Varchar(_)) => {
            crate::conversions::coerce_value(v, col.ty, &col.name, 0)
        }
        (v, _) => Ok(v),
    }
}

/// A RANGE child's bound under `parent`: a timestamptz key's literal is a
/// wall clock in the session's zone, as PostgreSQL reads it.
pub(crate) fn range_bound(
    eng: &crate::Engine,
    parent: &str,
    bound: Expr,
) -> Result<spg_storage::PartitionBound, EngineError> {
    let cat = eng.active_catalog();
    let schema = cat.get(parent).map(|t| t.schema());
    let key_ty = schema.and_then(|s| match s.partitioned_as() {
        Some(PartitionRole::Parent {
            key_column_positions,
            ..
        }) => key_column_positions.first().map(|p| s.columns[*p].ty),
        _ => None,
    });
    if key_ty == Some(spg_storage::DataType::Timestamptz)
        && crate::eval::is_unknown_string_literal(&bound)
    {
        let cast = Expr::Cast {
            expr: alloc::boxed::Box::new(bound),
            target: spg_sql::ast::CastTarget::Timestamptz,
        };
        let (row, sess) = (spg_storage::Row::new(Vec::new()), eng.dml_session());
        let ctx = crate::eval::EvalContext::new(&[], None).with_session(&sess);
        let micros = match crate::eval::eval_expr(&cast, &row, &ctx).map_err(EngineError::Eval)? {
            Value::Timestamp(m) => m,
            other => unreachable!("a cast to timestamptz gave {other:?}"),
        };
        return Ok(spg_storage::PartitionBound::TimestampTz(micros));
    }
    super::evaluate_partition_bound(bound, crate::partition_prune::textual_key(cat, parent))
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
        let role = cat.get(c).and_then(|t| t.schema().partition_role.clone());
        matches!(
            role,
            Some(PartitionRole::Hash {
                pg_placed: false,
                ..
            })
        )
    })
}
