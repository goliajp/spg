//! A scalar subquery's answer as the literal it is replaced with.

use spg_sql::ast::{CallSyntax, Expr, SelectItem, SelectStatement};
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
    // a relation's row keeps its row type, and an array of them theirs
    let row = match &value {
        Value::Composite(_) => crate::row_typeof::subquery_row(s, catalog),
        Value::RecordArray(_) | Value::Null if is_array_subquery(s) => (s.from.as_ref())
            .and_then(|f| f.primary.lateral_subquery.as_deref())
            .and_then(|q| crate::row_typeof::subquery_row(q, catalog))
            .map(|r| r + "[]"),
        // another query's array of rows, by the type its one column is described with
        Value::RecordArray(_) => {
            let typing = crate::describe_sample::Typing::Static;
            let cols = crate::describe::describe_select_columns(s, catalog, typing, &[], 0);
            (cols.first().and_then(|c| c.user_composite_type.as_deref()))
                .map(|k| alloc::format!("{}[]", spg_sql::namespace::display_key(k)))
        }
        _ => None,
    };
    // the subquery's record of its row type is read back as stored, not fitted again
    if let (Some(r), Value::Composite(_) | Value::RecordArray(_)) = (&row, &value)
        && let Some(key) = crate::record_array::source::named_row_type(catalog, r)
    {
        return Ok(crate::record_array::source::stored(
            crate::record_array::record_literal(value)?,
            &key,
        ));
    }
    let lit = crate::substitute::value_to_literal_expr_typed(value, declared)?;
    Ok(match lit {
        lit if row.is_some() => Expr::Cast {
            // over no rows, an empty array of the type
            expr: alloc::boxed::Box::new(if empty {
                Expr::Literal(spg_sql::ast::Literal::String(alloc::string::String::from(
                    "{}",
                )))
            } else {
                lit
            }),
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
    })
}

/// [`scalar_literal`] for an answer read before the statement runs, cast to
/// the enum its one column is of, so an assignment sees the enum, not text,
/// or to the type modifier it declares (`(select d from n)` of a
/// `numeric(5,2)` column is a `numeric(5,2)` on PostgreSQL).
pub(super) fn uncorrelated_literal(
    value: Value<'static>,
    column: Option<&spg_storage::ColumnSchema>,
    s: &SelectStatement,
    catalog: &spg_storage::Catalog,
) -> Result<Expr, EngineError> {
    use spg_storage::DataType as T;
    let fsp = column.and_then(|c| c.time_precision.or(c.mysql_fsp));
    if let Some(zero) = crate::zero_dates::literal_fsp(&value, fsp) {
        return Ok(zero);
    }
    // MySQL reads a CHAR without its trailing spaces
    let value = match value {
        Value::BpChar(c) if crate::mysql_div_zero::active() => {
            Value::text(alloc::string::String::from(c.trim_end_matches(' ')))
        }
        v => v,
    };
    let value = crate::record_array::answered(value, column, catalog)?;
    let lit = scalar_literal(value, column.map(|c| c.ty), s, catalog)?;
    let Some(col) = column else { return Ok(lit) };
    let target = match (&col.user_enum_type, col.ty) {
        // with its schema, as the path may reach another type of the name first
        (Some(key), T::TextArray) => alloc::format!("{}[]", spg_sql::namespace::written_key(key)),
        (Some(key), _) => spg_sql::namespace::written_key(key),
        (None, T::Numeric { precision, scale }) if precision > 0 => {
            alloc::format!("numeric({precision},{scale})")
        }
        (None, T::Varchar(n)) if n > 0 => alloc::format!("varchar({n})"),
        (None, T::Timestamp | T::Timestamptz | T::Time | T::TimeTz)
            if col.time_precision.or(col.mysql_fsp).is_some() =>
        {
            // MySQL's fractional seconds are its own field
            let p = col.time_precision.or(col.mysql_fsp).unwrap_or(6);
            let name = match col.ty {
                T::Timestamp => "timestamp",
                T::Timestamptz => "timestamptz",
                T::Time => "time",
                _ => "timetz",
            };
            alloc::format!("{name}({p})")
        }
        _ => return Ok(lit),
    };
    let inner = match lit {
        Expr::Cast { expr, .. } => *expr,
        other => other,
    };
    Ok(Expr::Cast {
        expr: alloc::boxed::Box::new(inner),
        target: spg_sql::ast::CastTarget::Named(target),
    })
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
/// `array_agg` of its one column. Saved SQL still needs the original
/// recognition rule because old catalogs stored the lowered aggregate.
pub(crate) fn is_array_subquery(s: &SelectStatement) -> bool {
    matches!(s.items.as_slice(), [SelectItem::Expr {
        expr: Expr::FunctionCall { name, args, syntax, .. },
        ..
    }] if *syntax != CallSyntax::WrittenArrayAggregate
        && name.eq_ignore_ascii_case("array_agg")
        && matches!(args.as_slice(), [Expr::Column(c)] if c.name == "__spg_arr_c"))
}
