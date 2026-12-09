//! What a SET gives a column, as the column holds it: the same of an
//! UPDATE, an `ON CONFLICT DO UPDATE` and a MERGE.

use spg_sql::ast::Expr;
use spg_storage::{ColumnSchema, Value};

use super::instant_source::{
    date_assignment_from_tstz, localize_assignment_to_tstz, naive_assignment_from_tstz,
    source_names_an_instant, uses_source_zone,
};
use crate::EngineError;
use crate::eval::{DateOrder, EvalContext, SessionCoercion};

/// `v`, which `e` answered, in the column's own words: a composite's fields
/// by their names, a date or time read under the session's order and zone.
pub(super) fn read(
    v: Value<'static>,
    e: &Expr,
    col: &ColumnSchema,
    ctx: &EvalContext<'_>,
    session: Option<&SessionCoercion>,
) -> Result<Value<'static>, EngineError> {
    let source = (ctx.catalog).map_or_else(Default::default, |c| {
        crate::record_array::source::Source::of(e, ctx.columns, c)
    });
    let v = crate::conversions::normalize_composite_for_column(v, col, ctx.catalog, &source)?;
    Ok(crate::eval::session_read_temporal_text(v, col.ty, session))
}

/// `v`, which `e` answered over the columns of `ctx`, fitted to `col`, the
/// table's column `at`.
pub(super) fn fit(
    v: Value<'static>,
    e: &Expr,
    (at, col): (usize, &ColumnSchema),
    ctx: &EvalContext<'_>,
    session: Option<&SessionCoercion>,
) -> Result<Value<'static>, EngineError> {
    let order = session.map_or(DateOrder::Mdy, |c| c.order);
    let instant =
        uses_source_zone(col.ty) && source_names_an_instant(e, ctx.columns, ctx.catalog, order);
    let v = date_assignment_from_tstz(v, col, instant, session)?;
    let v = crate::eval::cast::interval::coerce_for_column(v, col, at)?;
    let v = localize_assignment_to_tstz(v, col, instant, session)?;
    let v = naive_assignment_from_tstz(v, col, instant, session)?;
    let v = crate::conversions::round_to_column_fsp(v, col)?;
    let v = crate::conversions::round_to_column_float_md(v, col)?;
    let v = crate::user_type_arrays::conform(ctx.catalog, col, v)?;
    crate::conversions::check_unsigned_range(&v, col, at)?;
    Ok(v)
}

/// [`read`] and [`fit`] of a PostgreSQL session's value.
pub(super) fn of(
    v: Value<'static>,
    e: &Expr,
    target: (usize, &ColumnSchema),
    ctx: &EvalContext<'_>,
) -> Result<Value<'static>, EngineError> {
    let session = SessionCoercion::from_ctx(ctx);
    let v = read(v, e, target.1, ctx, session.as_ref())?;
    fit(v, e, target, ctx, session.as_ref())
}
