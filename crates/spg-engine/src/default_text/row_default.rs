//! A composite column's `ROW(…)` default, each argument converted to its
//! field's type as PostgreSQL 18.6 writes it: an untyped constant as a
//! constant of the field's type, length and all (`'q'::character
//! varying(3)`, `NULL::date`), a number of another type behind a cast
//! (`(3)::numeric`), one of the field's own type bare.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{Expr, Literal, UnOp};
use spg_storage::DataType;

/// A composite column's default deparsed while its type was unknown,
/// rewritten when it is a ROW, as the type `key`'s fields take it.
pub(crate) fn retype(col: &mut spg_storage::ColumnSchema, cat: &spg_storage::Catalog, key: &str) {
    let row = (col.default_text.as_deref()).and_then(|t| spg_sql::parser::parse_expression(t).ok());
    if let Some(Expr::FunctionCall { name, args, .. }) = row
        && name == "row"
        && let Some(def) = cat.composite_types().get(key)
        && let Some(text) = row_default(&args, &def.fields)
    {
        col.default_text = Some(text);
    }
}

/// The `ROW(…)` text; none when the arguments do not match the fields one
/// for one.
pub(crate) fn row_default(args: &[Expr], fields: &[(String, DataType)]) -> Option<String> {
    if args.len() != fields.len() {
        return None;
    }
    let items: Vec<String> = args
        .iter()
        .zip(fields)
        .map(|(e, (_, ty))| argument(e, *ty))
        .collect();
    Some(alloc::format!("ROW({})", items.join(", ")))
}

/// `ty` as a cast names it, its length or precision included.
fn sized(ty: DataType) -> String {
    match ty {
        DataType::Varchar(n) if n > 0 => alloc::format!("character varying({n})"),
        DataType::Char(n) if n > 0 => alloc::format!("character({n})"),
        DataType::Numeric { precision, scale } if precision > 0 => {
            alloc::format!("numeric({precision},{scale})")
        }
        _ => super::type_name(ty),
    }
}

fn argument(e: &Expr, ty: DataType) -> String {
    match e {
        Expr::Literal(Literal::Null) => alloc::format!("NULL::{}", sized(ty)),
        Expr::Literal(Literal::String(s)) => constant(&super::shown(s, ty), ty),
        Expr::Literal(Literal::Integer(n)) => integer(*n, ty),
        Expr::Unary {
            op: UnOp::Neg,
            expr,
        } if matches!(**expr, Expr::Literal(Literal::Integer(_))) => {
            let Expr::Literal(Literal::Integer(n)) = **expr else {
                return alloc::format!("{e}");
            };
            integer(-n, ty)
        }
        Expr::Literal(Literal::Numeric { .. }) if matches!(ty, DataType::Numeric { .. }) => {
            constant(&alloc::format!("{e}"), ty)
        }
        other => super::nested(other),
    }
}

/// An integer literal: `integer` when it fits, else `bigint`.
fn integer(n: i64, ty: DataType) -> String {
    let own = if i32::try_from(n).is_ok() {
        DataType::Int
    } else {
        DataType::BigInt
    };
    if own == ty {
        return constant(&alloc::format!("{n}"), ty);
    }
    match own {
        DataType::Int if n >= 0 => alloc::format!("({n})::{}", sized(ty)),
        _ => alloc::format!("({})::{}", constant(&alloc::format!("{n}"), own), sized(ty)),
    }
}

/// A constant of type `ty` whose value reads `text`: a non-negative
/// integer and a number bare (a sized number with its cast), a boolean as
/// the keyword, anything else quoted and typed.
fn constant(text: &str, ty: DataType) -> String {
    let unsigned = !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit() || b == b'.');
    match ty {
        DataType::Int if unsigned && !text.contains('.') => String::from(text),
        DataType::Numeric { precision: 0, .. } if unsigned => String::from(text),
        DataType::Numeric { .. } if unsigned => alloc::format!("{text}::{}", sized(ty)),
        DataType::Bool if matches!(text, "t" | "true") => String::from("true"),
        DataType::Bool if matches!(text, "f" | "false") => String::from("false"),
        _ => alloc::format!("{}::{}", super::quoted(text), sized(ty)),
    }
}
