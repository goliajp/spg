//! An outer composite column read inside a subquery or LATERAL body. The
//! stored cell is the record's JSON, which spliced as it is would compare
//! as `json` (`record = json`); it is spliced as the record, cast to the
//! column's type.

use alloc::borrow::Cow;

use spg_sql::ast::{CastTarget, Expr};
use spg_storage::{Catalog, ColumnSchema, Row, Value};

/// The record `v` holds when `col` is of a composite type `cat` knows.
pub(crate) fn rehydrated(
    v: &Value<'_>,
    col: Option<&ColumnSchema>,
    cat: &Catalog,
) -> Option<Value<'static>> {
    let type_name = col?.user_composite_type.as_deref()?;
    let ctx = crate::eval::EvalContext::new(&[], None).with_catalog(cat);
    crate::eval::resolve::json_to_composite(v, type_name, &ctx)
}

/// `v`, a record of `col`'s composite type, as `ROW(…)::type`.
pub(crate) fn typed(v: &Value<'static>, col: Option<&ColumnSchema>) -> Option<Expr> {
    let type_name = col?.user_composite_type.clone()?;
    let Value::Composite(fields) = v else {
        return None;
    };
    let row = crate::record_compare::rebuilt(fields.clone()).ok()?;
    Some(Expr::Cast {
        expr: alloc::boxed::Box::new(row),
        target: CastTarget::Named(type_name),
    })
}

/// The literal the outer cell `v` of column `col` is spliced as.
pub(crate) fn literal(
    v: Value<'static>,
    col: Option<&ColumnSchema>,
    cat: &Catalog,
) -> Result<Expr, crate::EngineError> {
    let record = match &v {
        Value::Composite(_) => Some(v.clone()),
        _ => rehydrated(&v, col, cat),
    };
    match record.and_then(|r| typed(&r, col)) {
        Some(e) => Ok(e),
        None => crate::substitute::value_to_literal_expr_typed(v, col.map(|c| c.ty)),
    }
}

/// `row` with each composite cell of `schema` rebuilt as its record.
pub(crate) fn rehydrated_row<'r>(
    row: &'r Row<'static>,
    schema: &[ColumnSchema],
    cat: &Catalog,
) -> Cow<'r, Row<'static>> {
    if schema.iter().all(|c| c.user_composite_type.is_none()) {
        return Cow::Borrowed(row);
    }
    let mut owned = row.clone();
    for (cell, col) in owned.values.iter_mut().zip(schema) {
        if let Some(record) = rehydrated(cell, Some(col), cat) {
            *cell = record;
        }
    }
    Cow::Owned(owned)
}
