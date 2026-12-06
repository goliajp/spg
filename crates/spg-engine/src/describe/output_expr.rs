//! The shape of an expression that is an output column.

use spg_sql::ast::Expr;
use spg_storage::{Catalog, ColumnSchema, DataType};

use super::{ExprShape, Typing, describe_expr_in, outer_scope, pg_select_item_name, sibling_type};

/// The shape of an expression that is an output column: the static walk, with a computed
/// expression's type taken from evaluating it on representative values (`describe_sample`), since
/// the wire carries the evaluator's value. Called only where a result's columns are decided, never
/// per row from `describe_expr_in`.
pub(crate) fn describe_output_expr(
    e: &Expr,
    schema_cols: &[ColumnSchema],
    cat: Option<&Catalog>,
    typing: Typing,
) -> Option<ExprShape> {
    if let Some(ty) = super::series::srf_call_type(e, schema_cols, cat)
        && !cat.is_some_and(|c| super::routine_shape::calls_user_function(e, schema_cols, c))
    {
        return Some(ExprShape {
            name: pg_select_item_name(e, schema_cols),
            ty,
            nullable: true,
        });
    }
    let Typing::Evaluated(dialect) = typing else {
        return describe_expr_in(e, schema_cols, cat);
    };
    if let (Expr::ScalarSubquery(inner), Some(cat)) = (e, cat) {
        return outer_scope::subquery_shape(inner, schema_cols, cat, typing)
            .ok()
            .flatten();
    }
    let described = describe_expr_in(e, schema_cols, cat);
    // the sampling below has no catalog, so it would run the built-in of the name
    if cat.is_some_and(|c| super::routine_shape::calls_user_function(e, schema_cols, c)) {
        return described;
    }
    if matches!(dialect, crate::describe_sample::Dialect::MySql)
        && let Some((ty, _)) = crate::eval::mysql_compound_interval::time_result(e, schema_cols)
    {
        return Some(ExprShape {
            name: pg_select_item_name(e, schema_cols),
            ty,
            nullable: true,
        });
    }
    if matches!(
        e,
        Expr::Column(_)
            | Expr::Literal(_)
            | Expr::Cast { .. }
            | Expr::Case { .. }
            | Expr::ScalarSubquery(_)
            | Expr::Exists { .. }
            | Expr::InSubquery { .. }
            | Expr::WindowFunction { .. }
            | Expr::AggregateOrdered { .. }
            | Expr::Placeholder(_)
    ) {
        return described;
    }
    let Some(ty) = crate::describe_sample::sampled_type(e, schema_cols, dialect) else {
        return described;
    };
    match described {
        // The static answer stands when it names a type the value's own encoding also serves:
        // several types share one value representation (`timestamp` / `timestamptz`, `json` /
        // `jsonb`, `bit` / `varbit`), and there the value cannot tell them apart but the static
        // rules can. a numeric keeps its precision only where a value passes through unchanged,
        // which of the calls only the conditional family does
        Some(mut sh)
            if matches!(sh.ty, DataType::Numeric { .. }) && !sibling_type::passes_through(e) =>
        {
            sh.ty = ty;
            Some(sh)
        }
        Some(sh) if crate::describe_sample::same_encoding(&sh.ty, &ty) => Some(sh),
        Some(mut sh) => {
            sh.ty = ty;
            Some(sh)
        }
        None => Some(ExprShape {
            name: pg_select_item_name(e, schema_cols),
            ty,
            nullable: true,
        }),
    }
}
