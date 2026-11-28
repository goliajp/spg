//! A constant beside a typed operand, as PostgreSQL's deparse prints it:
//! a string cast to the operand's type and spelt as that type spells the
//! value, a number cast where PostgreSQL inserts a coercion.

use alloc::format;
use alloc::string::String;

use spg_sql::ast::{Expr, Literal, UnOp};
use spg_storage::DataType;

use super::{Ctx, render};

pub(super) fn typed_literal(e: &Expr, ty: Option<&str>, cx: &Ctx<'_>) -> String {
    match (e, ty) {
        (Expr::Literal(Literal::String(s)), Some(t)) => super::casts::constant(s, t),
        (Expr::Literal(Literal::Null), Some(t)) => format!("NULL::{t}"),
        // a number meeting another type prints PG's coercion,
        // `(n > (0)::numeric)`; a decimal is already numeric
        // a negative one around its own quoted form, `('-1'::integer)::numeric`
        (
            Expr::Unary {
                op: UnOp::Neg,
                expr,
            },
            Some(t),
        ) if matches!(&**expr, Expr::Literal(lit) if number_needs_cast(lit, t)) => {
            let inner = render(e, cx);
            if cx.pretty {
                format!("{inner}::{t}")
            } else {
                format!("({inner})::{t}")
            }
        }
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
    // a minus is a node of its own, cast by the caller
    let non_negative = match lit {
        Literal::Integer(_) => true,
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
            // an integer constant is an int4 one when it fits
            "bigint" => matches!(lit, Literal::Integer(n) if i32::try_from(*n).is_ok()),
            // an integer constant meeting an oid is coerced to it
            "oid" => matches!(lit, Literal::Integer(n) if i32::try_from(*n).is_ok()),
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
        "timestamp with time zone" => DataType::Timestamptz,
        "time without time zone" => DataType::Time,
        "time with time zone" => DataType::TimeTz,
        "interval" => DataType::Interval,
        "uuid" => DataType::Uuid,
        "jsonb" => DataType::Jsonb,
        _ => return String::from(src),
    };
    // an instant keeps its `+00`, which the reading session's zone replaces
    match crate::conversions::coerce_value(
        spg_storage::Value::text(String::from(src)),
        target,
        "",
        0,
    ) {
        Ok(spg_storage::Value::Timestamp(t)) if target == DataType::Timestamptz => {
            crate::eval::format_timestamptz_at(t, 0)
        }
        Ok(v) => crate::eval::value_to_text(&v),
        Err(_) => String::from(src),
    }
}

/// The type argument `i` of a call takes when PostgreSQL resolves it: a
/// number constant keeps its own type where an overload takes it, so
/// `abs(3)` and `round('-2.5'::numeric)` print bare; else the type an
/// unknown argument resolves to, `sqrt((2)::double precision)`.
pub(super) fn parameter_type(name: &str, n: usize, i: usize, arg: &Expr) -> Option<&'static str> {
    let lit = match arg {
        Expr::Unary {
            op: UnOp::Neg,
            expr,
        } => &**expr,
        other => other,
    };
    let own = match lit {
        Expr::Literal(Literal::Integer(v)) if i32::try_from(*v).is_ok() => Some(23),
        Expr::Literal(Literal::Integer(_)) => Some(20),
        Expr::Literal(Literal::Float(_) | Literal::Numeric { .. } | Literal::NumericBig(_)) => {
            Some(1700)
        }
        _ => None,
    };
    if own.is_some_and(|o| crate::default_text::overload_types(name, n, i).contains(&o)) {
        return None;
    }
    crate::default_text::printed_argument_type(name, n, i)
}

/// A minus over a number literal, which PostgreSQL folds into a constant,
/// or the one integer the parser folds itself (`-2147483648`).
pub(super) fn negative(e: &Expr) -> bool {
    matches!(e, Expr::Literal(Literal::Integer(n)) if *n < 0)
        || matches!(e, Expr::Unary { op: UnOp::Neg, expr }
            if crate::default_text::negative_constant(expr).is_some())
}

/// A constant PostgreSQL spells apart from SPG's Display: a boolean in
/// lower case, an integer wider than int4 as a bigint and a negative one
/// quoted, an interval in its output form, a whole numeric quoted so it
/// does not read as an integer; `None` for the rest.
pub(super) fn constant(e: &Expr, lit: &Literal) -> Option<String> {
    Some(match lit {
        Literal::Bool(b) => String::from(if *b { "true" } else { "false" }),
        Literal::Integer(n) if i32::try_from(*n).is_err() => format!("'{n}'::bigint"),
        Literal::Integer(n) if *n < 0 => format!("'{n}'::integer"),
        Literal::Interval { .. } => format!(
            "'{}'::interval",
            crate::eval::value_to_text(&crate::eval::literal_to_value(lit))
        ),
        Literal::Numeric { .. } | Literal::NumericBig(_) => crate::default_text::number(e),
        _ => return None,
    })
}

/// The type a LIKE pattern is printed as, given its operand's: a name matches a text pattern
/// (`name ~~ text`).
pub(super) fn pattern_type(operand: Option<String>) -> Option<String> {
    operand.map(|t| if t == "name" { String::from("text") } else { t })
}

/// The type PostgreSQL's deparse names a constant of this type with, if any.
pub(super) fn pg_literal_type_name(ty: DataType) -> Option<String> {
    let name = match ty {
        DataType::Text | DataType::Varchar(_) => "text",
        DataType::Numeric { .. } => "numeric",
        DataType::Float | DataType::Real => "double precision",
        DataType::Date => "date",
        DataType::Timestamp => "timestamp without time zone",
        DataType::Timestamptz => "timestamp with time zone",
        DataType::Interval => "interval",
        DataType::Uuid => "uuid",
        DataType::Jsonb => "jsonb",
        DataType::Name => "name",
        ty if spg_storage::shapeable(ty) => crate::eval::pg_typeof_name_for_datatype(ty)?,
        _ => return None,
    };
    Some(String::from(name))
}
