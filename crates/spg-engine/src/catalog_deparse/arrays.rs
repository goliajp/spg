//! `ARRAY[…]` as PostgreSQL's deparse writes it: the array takes the common
//! type of its elements (text when every one is untyped), and each element
//! is written at that type, an untyped one as a constant of it and a
//! narrower number cast to it.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{Expr, Literal};
use spg_storage::{ColumnSchema, DataType};

use super::{Ctx, literal_type, literals::typed_literal, render};

fn untyped(e: &Expr) -> bool {
    matches!(e, Expr::Literal(Literal::String(_) | Literal::Null))
}

/// The order numeric types widen in; `None` for any other type.
fn numeric_rank(t: DataType) -> Option<u8> {
    Some(match t {
        DataType::SmallInt => 0,
        DataType::Int => 1,
        DataType::BigInt => 2,
        DataType::Numeric { .. } => 3,
        DataType::Real => 4,
        DataType::Float => 5,
        _ => return None,
    })
}

/// The element type an `ARRAY[…]` takes, where it can be told.
pub(crate) fn element_type(items: &[Expr], cols: &[ColumnSchema]) -> Option<DataType> {
    let mut known = Vec::new();
    for i in items.iter().filter(|i| !untyped(i)) {
        known.push(crate::describe::describe_expr_type(i, cols)?);
    }
    let Some(&first) = known.first() else {
        return (!items.is_empty()).then_some(DataType::Text);
    };
    if known.iter().all(|t| *t == first) {
        return Some(first);
    }
    let ranked = (known.iter())
        .map(|t| numeric_rank(*t).map(|r| (r, *t)))
        .collect::<Option<Vec<_>>>()?;
    ranked.into_iter().max_by_key(|(r, _)| *r).map(|(_, t)| t)
}

pub(super) fn render_array(items: &[Expr], cx: &Ctx<'_>) -> String {
    let ty = element_type(items, cx.cols);
    let name = ty.map(|t| {
        super::literals::pg_literal_type_name(t)
            .unwrap_or_else(|| crate::system_catalog::pg_data_type_text(t))
    });
    let parts: Vec<String> = (items.iter())
        .map(|i| match (name.as_deref(), ty) {
            (Some(n), _) if untyped(i) => super::literals::typed_literal(i, Some(n), cx),
            (Some(n), Some(t))
                if numeric_rank(t).is_some()
                    && crate::describe::describe_expr_type(i, cx.cols) != Some(t) =>
            {
                match i {
                    Expr::Literal(_) => super::literals::typed_literal(i, Some(n), cx),
                    _ => format!("({})::{n}", render(i, cx)),
                }
            }
            _ => render(i, cx),
        })
        .collect();
    format!("ARRAY[{}]", parts.join(", "))
}

pub(super) fn comparison_source(array: &Expr, label: &Expr, cx: &Ctx<'_>) -> String {
    let ty = literal_type(label, cx);
    match array {
        Expr::Array(items) => {
            let items: Vec<String> = items
                .iter()
                .map(|i| typed_literal(i, ty.as_deref(), cx))
                .collect();
            format!("ARRAY[{}]", items.join(", "))
        }
        // an array constant written as a string is typed as one
        Expr::Literal(Literal::String(text)) => {
            let elem = match crate::describe::describe_expr_type(label, cx.cols) {
                Some(DataType::Varchar(_)) => Some(String::from("text")),
                ty => ty.map(crate::system_catalog::pg_data_type_text),
            };
            match elem {
                Some(t) => format!("'{}'::{t}[]", text.replace('\'', "''")),
                None => render(array, cx),
            }
        }
        // a bare subquery brings its own parentheses
        Expr::ScalarSubquery(s) if cx.view.is_some() && s.written_array_query().is_none() => {
            let laid = render(array, cx);
            String::from(&laid[1..laid.len().saturating_sub(1)])
        }
        other => render(other, cx),
    }
}
