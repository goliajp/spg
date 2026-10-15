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
    catalog: &spg_storage::Catalog,
) -> Result<Expr, EngineError> {
    use spg_storage::DataType as D;
    let empty = value.is_null() && is_array_subquery(s);
    // arrays stacked into one more dimension keep the element array's
    // type, which the stacked type does not say for every element type
    let declared = match declared {
        Some(D::IntArray2D | D::BigIntArray2D | D::BoolArray2D | D::TextArray2D) if empty => {
            stacked_array_type(s, catalog).or(declared)
        }
        d => d,
    };
    // a relation's row keeps its row type
    let row = matches!(value, Value::Composite(_))
        .then(|| crate::row_typeof::subquery_row(s, catalog))
        .flatten();
    Ok(
        match crate::substitute::value_to_literal_expr_typed(value, declared)? {
            lit if row.is_some() => Expr::Cast {
                expr: alloc::boxed::Box::new(lit),
                target: spg_sql::ast::CastTarget::Named(spg_sql::namespace::key_from_text(
                    &row.unwrap_or_default(),
                )),
            },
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

/// The type of the arrays `ARRAY(subquery)` stacks, from the subquery's
/// one column.
fn stacked_array_type(
    s: &SelectStatement,
    catalog: &spg_storage::Catalog,
) -> Option<spg_storage::DataType> {
    let inner = s.from.as_ref()?.primary.lateral_subquery.as_deref()?;
    crate::describe::describe_select_columns(
        inner,
        catalog,
        crate::describe_sample::Typing::Static,
        &[],
        0,
    )
    .first()
    .map(|c| c.ty)
    .filter(|t| crate::conversions::array_element_type(*t).is_some())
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
