//! A constant beside a typed operand, as PostgreSQL's deparse prints it:
//! a string cast to the operand's type and spelt as that type spells the
//! value, a number cast where PostgreSQL inserts a coercion.

use alloc::format;
use alloc::string::String;

use spg_sql::ast::{Expr, Literal};
use spg_storage::DataType;

use super::{Ctx, render};

pub(super) fn typed_literal(e: &Expr, ty: Option<&str>, cx: &Ctx<'_>) -> String {
    match (e, ty) {
        (Expr::Literal(Literal::String(s)), Some(t)) => {
            format!("'{}'::{t}", normalise_constant(s, t).replace('\'', "''"))
        }
        // a number meeting another type prints PG's coercion,
        // `(n > (0)::numeric)`; a decimal is already numeric
        (Expr::Literal(lit), Some(t)) if number_needs_cast(lit, t) => {
            let inner = render(e, cx);
            if cx.pretty {
                format!("{inner}::{t}")
            } else {
                format!("({inner})::{t}")
            }
        }
        _ => render(e, cx),
    }
}

/// Whether PostgreSQL prints a cast around this numeric constant when it
/// meets a column of type `target`.
fn number_needs_cast(lit: &Literal, target: &str) -> bool {
    let is_exact_decimal = matches!(lit, Literal::Numeric { .. } | Literal::NumericBig(_));
    let is_number = is_exact_decimal || matches!(lit, Literal::Integer(_) | Literal::Float(_));
    // A negative constant is printed by PostgreSQL in a quoted form of
    // its own (`('-1'::integer)::numeric`), which this does not
    // reproduce; leaving it alone is the rendering SPG already gives.
    let non_negative = match lit {
        Literal::Integer(n) => *n >= 0,
        Literal::Float(x) => *x >= 0.0,
        Literal::Numeric { unscaled, .. } => *unscaled >= 0,
        Literal::NumericBig(s) => !s.starts_with('-'),
        _ => false,
    };
    is_number
        && non_negative
        && match target {
            "numeric" => !is_exact_decimal,
            "double precision" => true,
            _ => false,
        }
}

/// The text PostgreSQL prints inside a typed constant: the value as its
/// own type spells it, not as the statement wrote it (`'2020-1-1'::date`
/// is printed `'2020-01-01'::date`, and a uuid comes back lower case).
/// The literal stands when SPG cannot read it as that type — the same
/// rule the rest of this file follows.
pub(super) fn normalise_constant(src: &str, ty: &str) -> String {
    let target = match ty {
        "date" => DataType::Date,
        "timestamp without time zone" => DataType::Timestamp,
        "interval" => DataType::Interval,
        "uuid" => DataType::Uuid,
        "jsonb" => DataType::Jsonb,
        _ => return String::from(src),
    };
    crate::conversions::coerce_value(spg_storage::Value::text(String::from(src)), target, "", 0)
        .map_or_else(|_| String::from(src), |v| crate::eval::value_to_text(&v))
}
