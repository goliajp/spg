//! A column default's text as PostgreSQL prints it (`pg_get_expr`), which
//! `information_schema.columns`, `pg_attrdef` and the dump read: a
//! constant carries the type PostgreSQL resolved for it (`'x'::text`,
//! `'01:00:00'::interval`, `NULL::integer`, `(2)::numeric`), a sequence
//! function's argument is a regclass, and `AT TIME ZONE`, `COALESCE` and
//! the keyword functions keep their SQL spelling.

use alloc::string::String;

use spg_sql::ast::{BinOp, CastTarget, Expr, Literal, UnOp};
use spg_storage::{DataType, Value};

pub(crate) mod builtin_procs;
mod call_casts;
mod calls;
pub(crate) mod domain_casts;
mod negation;
mod range_family;
mod resolve;
pub(crate) mod row_default;
mod unlisted_casts;
mod unlisted_operators;
pub(crate) mod user_call_args;
pub(crate) mod user_resolve;
mod variadic_args;
pub(crate) use call_casts::widen_call;
use calls::call;
pub(crate) use calls::{
    argument_type, overload_types, printed_argument_type, typed_unknown_args, typed_unknown_args_by,
};
pub(crate) use negation::negative_constant;
pub(crate) use resolve::{
    Arg, Unresolved, operator_result, pick_operator, polymorphic, resolve, resolve_operator,
    untyped_operand, untyped_type,
};

/// The name PostgreSQL prints for `ty`, `character varying` or `name`.
pub(crate) fn type_name(ty: DataType) -> String {
    if let Some(name) = crate::stmt_ranges::type_name(ty) {
        return String::from(name);
    }
    if let Some(name) = crate::system_catalog::extension_types::type_of(ty) {
        return String::from(name);
    }
    crate::conversions::regtype_oid_to_name(crate::system_catalog::pg_type_oid(ty)).map_or_else(
        || crate::conversions::pg_type_name_for_error(ty),
        String::from,
    )
}

pub(super) fn quoted(s: &str) -> String {
    alloc::format!("'{}'", s.replace('\'', "''"))
}

/// The default `expr` of a column of type `col_ty`; none for a NULL,
/// which PostgreSQL does not record as a default.
pub(crate) fn deparse_default(expr: &Expr, col_ty: DataType) -> Option<String> {
    let inner = match expr {
        Expr::Cast { expr, .. } => expr.as_ref(),
        e => e,
    };
    Some(match (expr, inner) {
        (_, Expr::Literal(Literal::Null)) => return None,
        // a bare string constant is converted to the column's type
        (Expr::Literal(Literal::String(s)), _) => constant(s, col_ty),
        _ => nested(&crate::ddl::policy_names::written_names(expr)),
    })
}

/// A string constant of type `ty` as PostgreSQL prints the value it was
/// converted to, before any length or scale of the column applies: a
/// non-negative integer, a number with a decimal point and a boolean
/// bare, anything else quoted and typed. Text the type refuses stays as written.
pub(super) fn constant(s: &str, ty: DataType) -> String {
    let shown = shown(s, ty);
    let digits = !shown.is_empty() && shown.bytes().all(|b| b.is_ascii_digit() || b == b'.');
    match ty {
        DataType::Int if digits => shown,
        DataType::Numeric { .. } if digits && shown.contains('.') => shown,
        DataType::Bool if matches!(shown.as_str(), "t" | "f" | "true" | "false") => {
            String::from(if shown.starts_with('t') {
                "true"
            } else {
                "false"
            })
        }
        DataType::Char(_) => alloc::format!("{}::bpchar", quoted(&shown)),
        _ => alloc::format!("{}::{}", quoted(&shown), type_name(ty)),
    }
}

/// A default deparsed while its column was the text placeholder, as the
/// column's resolved type `ty` prints it: `'$.x'::text` becomes
/// `'$."x"'::jsonpath`. Anything but a string constant stays as it is.
pub(crate) fn retyped(text: String, ty: DataType) -> String {
    let literal = (text
        .strip_suffix("::text")
        .or_else(|| text.strip_suffix("::text[]")))
    .and_then(|t| t.strip_prefix('\''))
    .and_then(|t| t.strip_suffix('\''));
    match literal {
        Some(l) if !l.replace("''", "").contains('\'') => constant(&l.replace("''", "'"), ty),
        _ => text,
    }
}

/// The text of the value `s` converts to as a `ty`, or `s` itself.
pub(super) fn shown(s: &str, ty: DataType) -> String {
    let text = Value::text(String::from(s));
    match ty {
        DataType::Char(_) => Some(String::from(s)),
        DataType::Numeric { .. } => {
            crate::eval::cast::cast_value(text, CastTarget::Named(String::from("numeric")))
                .ok()
                .map(|v| crate::eval::value_to_text(&v))
        }
        _ => crate::conversions::coerce_value(text, ty, "", 0)
            .ok()
            .map(|v| crate::eval::value_to_text_typed(&v, &ty)),
    }
    .unwrap_or_else(|| String::from(s))
}

/// The type a cast with a length or precision names, `numeric(5,2)` or
/// `timestamp(2) with time zone`; none for a cast without one.
fn sized_type(target: &CastTarget, ty: DataType) -> Option<String> {
    let size = match (target, ty) {
        (CastTarget::Named(name), _) if name.contains('(') => {
            String::from(name.split_once('(')?.1.strip_suffix(')')?)
        }
        // a `char` without a length is one character long
        (_, DataType::Char(n)) if n > 0 => alloc::format!("{n}"),
        _ => return None,
    };
    let base = type_name(ty);
    let temporal = matches!(
        ty,
        DataType::Time | DataType::TimeTz | DataType::Timestamp | DataType::Timestamptz
    );
    Some(match base.split_once(' ') {
        Some((head, zone)) if temporal => alloc::format!("{head}({size}) {zone}"),
        _ => alloc::format!("{base}({size})"),
    })
}

/// A cast in a default: a string constant folds into the type cast to,
/// with a length or precision applied after it; anything else converts at run time, `(5)::bigint`.
fn cast(e: &Expr, inner: &Expr, target: &CastTarget) -> String {
    let Some(ty) = crate::describe::describe_expr_type(e, &[]) else {
        return match inner {
            // a written `public` is shown bare, as the default search path finds it
            Expr::Literal(Literal::String(s)) => match target {
                CastTarget::Named(n) if spg_sql::namespace::schema_of(n) == "public" => {
                    alloc::format!("{}::{}", quoted(s), spg_sql::namespace::bare_of(n))
                }
                _ => alloc::format!("{}::{target}", quoted(s)),
            },
            _ => alloc::format!("{e}"),
        };
    };
    let sized = sized_type(target, ty);
    match (inner, &sized) {
        (Expr::Literal(Literal::String(s)), None) => constant(s, ty),
        (Expr::Literal(Literal::String(s)), Some(full)) => {
            let shown = shown(s, ty);
            let number =
                shown.contains('.') && shown.bytes().all(|b| b.is_ascii_digit() || b == b'.');
            if number && matches!(ty, DataType::Numeric { .. }) {
                alloc::format!("{shown}::{full}")
            } else {
                alloc::format!("{}::{full}", quoted(&shown))
            }
        }
        (
            Expr::Literal(Literal::Float(_) | Literal::NumericBig(_) | Literal::Numeric { .. }),
            _,
        ) if matches!(ty, DataType::Numeric { .. }) => {
            sized.map_or_else(|| number(inner), |full| alloc::format!("{inner}::{full}"))
        }
        _ => alloc::format!(
            "({})::{}",
            nested(inner),
            sized.unwrap_or_else(|| type_name(ty))
        ),
    }
}

/// A number constant: bare with digits after its point, typed numeric
/// otherwise, since a bare `1000` would read back as an integer.
pub(crate) fn number(e: &Expr) -> String {
    let shown = alloc::format!("{e}");
    match shown.strip_suffix('.') {
        None if shown.contains('.') => shown,
        whole => alloc::format!("'{}'::numeric", whole.unwrap_or(&shown)),
    }
}

fn interval(text: &str) -> Option<String> {
    let v = crate::eval::cast::cast_value(Value::text(String::from(text)), CastTarget::Interval)
        .ok()?;
    let Value::Interval {
        months,
        days,
        micros,
        kind,
    } = v
    else {
        return None;
    };
    let shown = crate::eval::format_interval_kinded(months, days, micros, kind);
    Some(alloc::format!("{}::interval", quoted(&shown)))
}

fn is_integer(e: &Expr) -> bool {
    matches!(
        crate::describe::describe_expr_type(e, &[]),
        Some(DataType::SmallInt | DataType::Int | DataType::BigInt)
    )
}

fn is_numeric(e: &Expr) -> bool {
    matches!(
        crate::describe::describe_expr_type(e, &[]),
        Some(DataType::Numeric { .. })
    )
}

/// A part of a default, inside the whole.
pub(super) fn nested(e: &Expr) -> String {
    match e {
        Expr::Cast { expr, target } => match expr.as_ref() {
            Expr::Literal(Literal::String(s)) if matches!(target, CastTarget::Interval) => {
                interval(s).unwrap_or_else(|| alloc::format!("{e}"))
            }
            Expr::Literal(
                Literal::String(_)
                | Literal::Float(_)
                | Literal::NumericBig(_)
                | Literal::Numeric { .. },
            )
            | Expr::FunctionCall { .. } => cast(e, expr, target),
            // an integer cast to integer is that constant
            Expr::Literal(Literal::Integer(_))
                if crate::describe::describe_expr_type(e, &[]) == Some(DataType::Int) =>
            {
                nested(expr)
            }
            Expr::Cast { .. } => domain_casts::cast_of_cast(e, expr, target),
            Expr::Literal(Literal::Null) => crate::describe::describe_expr_type(e, &[])
                .map_or_else(
                    || alloc::format!("{e}"),
                    |t| alloc::format!("NULL::{}", type_name(t)),
                ),
            Expr::Array(items) if items.is_empty() => {
                let ty = crate::describe::describe_expr_type(e, &[]);
                ty.map_or_else(
                    || alloc::format!("{e}"),
                    |t| alloc::format!("ARRAY[]::{}", type_name(t)),
                )
            }
            _ => alloc::format!("{e}"),
        },
        Expr::Literal(Literal::Interval { text, .. }) => {
            interval(text).unwrap_or_else(|| alloc::format!("{e}"))
        }
        Expr::Literal(Literal::Float(_) | Literal::NumericBig(_) | Literal::Numeric { .. }) => {
            number(e)
        }
        // an integer wider than int4 is a bigint constant, and a negative one quoted
        Expr::Literal(Literal::Integer(n)) if i32::try_from(*n).is_err() => {
            alloc::format!("'{n}'::bigint")
        }
        Expr::Literal(Literal::Integer(n)) if *n < 0 => alloc::format!("'{n}'::integer"),
        Expr::Literal(Literal::Bool(b)) => String::from(if *b { "true" } else { "false" }),
        Expr::Unary {
            op: UnOp::Neg,
            expr: inner,
        } => negation::negated(inner),
        Expr::FunctionCall { name, args, .. } => call(e, name, args),
        // a string constant under COLLATE is a text one: `('f'::text COLLATE "C")`
        Expr::Collate {
            expr, collation, ..
        } if matches!(**expr, Expr::Literal(Literal::String(_))) => {
            use spg_sql::keywords::quote;
            let name = match collation.split_once(spg_sql::namespace::SEP) {
                Some(_) => {
                    let (schema, bare) = spg_sql::namespace::split_key(collation);
                    alloc::format!("{}.{}", quote(schema), quote(bare))
                }
                None => quote(collation),
            };
            alloc::format!("({expr}::text COLLATE {name})")
        }
        Expr::Binary { lhs, op, rhs } => {
            // an integer beside a numeric is converted to it
            let promote = is_numeric(lhs) || is_numeric(rhs);
            let side = |s: &Expr| match s {
                Expr::Literal(Literal::String(t)) if matches!(op, BinOp::Concat) => {
                    alloc::format!("{}::text", quoted(t))
                }
                Expr::Literal(Literal::String(_)) => alloc::format!("{s}"),
                _ if promote && is_integer(s) => alloc::format!("({})::numeric", nested(s)),
                other => nested(other),
            };
            alloc::format!("({} {op} {})", side(lhs), side(rhs))
        }
        _ => alloc::format!("{e}"),
    }
}
