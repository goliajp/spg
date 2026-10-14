//! A scalar subquery's answer as the literal it is replaced with.

use spg_sql::ast::{Expr, SelectItem, SelectStatement};
use spg_storage::Value;

use crate::EngineError;

/// A scalar subquery's answer as a literal of the type it declared;
/// `ARRAY(subquery)` over no rows is an empty array of its type.
pub(super) fn scalar_literal(
    value: Value<'static>,
    declared: Option<spg_storage::DataType>,
    s: &SelectStatement,
) -> Result<Expr, EngineError> {
    let empty = value.is_null() && is_array_subquery(s);
    Ok(
        match crate::substitute::value_to_literal_expr_typed(value, declared)? {
            Expr::Cast { target, .. } if empty => Expr::Cast {
                expr: alloc::boxed::Box::new(Expr::Literal(spg_sql::ast::Literal::String(
                    alloc::string::String::from("{}"),
                ))),
                target,
            },
            other => other,
        },
    )
}

/// Whether `s` is what the parser makes of `ARRAY(subquery)`: the
/// `array_agg` of its one column.
fn is_array_subquery(s: &SelectStatement) -> bool {
    matches!(s.items.as_slice(), [SelectItem::Expr {
        expr: Expr::FunctionCall { name, args, .. },
        ..
    }] if name.eq_ignore_ascii_case("array_agg")
        && matches!(args.as_slice(), [Expr::Column(c)] if c.name == "__spg_arr_c"))
}
