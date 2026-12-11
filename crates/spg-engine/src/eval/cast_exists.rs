//! An explicit cast PostgreSQL has no conversion for is refused before
//! any conversion runs, naming both types: `1::date` is `cannot cast type
//! integer to date`, not the date one day after the epoch.

use spg_sql::ast::{CastTarget, Expr};
use spg_storage::{ColumnSchema, DataType, Value};

use super::EvalError;
use crate::casts::{castable, written_as};
use crate::conversions::pg_type_name_for_error;

/// The spellings of a cast target this check knows without a catalog.
const NAMED: &[(&str, DataType)] = &[
    ("time", DataType::Time),
    ("time without time zone", DataType::Time),
    ("timetz", DataType::TimeTz),
    ("time with time zone", DataType::TimeTz),
    ("timestamp", DataType::Timestamp),
    ("timestamp without time zone", DataType::Timestamp),
    ("timestamptz", DataType::Timestamptz),
    ("timestamp with time zone", DataType::Timestamptz),
    ("interval", DataType::Interval),
    ("money", DataType::Money),
    ("inet", DataType::Inet),
    ("cidr", DataType::Cidr),
    ("macaddr", DataType::Macaddr),
    ("macaddr8", DataType::Macaddr8),
    ("point", DataType::Point),
    ("oid", DataType::Oid),
    ("bit", DataType::Bit(1)),
    ("varbit", DataType::BitVarying(0)),
    ("bit varying", DataType::BitVarying(0)),
    ("xml", DataType::Xml),
    ("json", DataType::Json),
    ("jsonb", DataType::Jsonb),
    ("int", DataType::Int),
    ("bigint", DataType::BigInt),
    ("float", DataType::Float),
];

fn target_type(target: &CastTarget) -> Option<DataType> {
    Some(match target {
        CastTarget::Int => DataType::Int,
        CastTarget::BigInt => DataType::BigInt,
        CastTarget::Float => DataType::Float,
        CastTarget::Text => DataType::Text,
        CastTarget::Bool => DataType::Bool,
        CastTarget::Date => DataType::Date,
        CastTarget::Timestamp => DataType::Timestamp,
        CastTarget::Timestamptz => DataType::Timestamptz,
        CastTarget::Interval => DataType::Interval,
        CastTarget::Json => DataType::Json,
        CastTarget::Jsonb => DataType::Jsonb,
        CastTarget::Uuid => DataType::Uuid,
        CastTarget::Bytea => DataType::Bytes,
        CastTarget::TextArray => DataType::TextArray,
        CastTarget::IntArray => DataType::IntArray,
        CastTarget::BigIntArray => DataType::BigIntArray,
        CastTarget::Named(n) => match NAMED.iter().find(|(k, _)| n.eq_ignore_ascii_case(k)) {
            Some((_, t)) => *t,
            None => super::cast::plain_named_target(n)?,
        },
        _ => return None,
    })
}

/// Refuse casting `v`, the value `expr` gave, to `target` when no cast
/// exists: from the type `expr` is written with where the value can be
/// of it, else from any type the value may stand for.
pub(super) fn refuse_missing(
    expr: &Expr,
    target: &CastTarget,
    v: &Value<'_>,
    columns: &[ColumnSchema],
) -> Result<(), EvalError> {
    if let (Value::Composite(_), Some(to)) = (v, built_in_range(target)) {
        return Err(EvalError::TypeMismatch {
            detail: alloc::format!("cannot cast type record to {}", pg_type_name_for_error(to)),
        });
    }
    let Some(from) = v.data_type() else {
        return Ok(());
    };
    let Some(to) = target_type(target) else {
        return Ok(());
    };
    if castable(from, to) && !(from == DataType::BigInt && written_oid(expr, columns)) {
        return Ok(());
    }
    let written = crate::describe::describe_expr(expr, columns).map(|s| s.ty);
    let family = written_as(from);
    let allowed = match written {
        // the written type decides when the value can be one of it
        Some(w) if family.is_empty() || family.contains(&w) => castable(w, to),
        _ => family.iter().chain(&written).any(|&w| castable(w, to)),
    };
    if allowed {
        return Ok(());
    }
    Err(EvalError::TypeMismatch {
        detail: alloc::format!(
            "cannot cast type {} to {}",
            pg_type_name_for_error(written.unwrap_or(from)),
            pg_type_name_for_error(to)
        ),
    })
}

/// A built-in range or multirange type `target` names, bare or written in
/// `pg_catalog`.
fn built_in_range(target: &CastTarget) -> Option<DataType> {
    let CastTarget::Named(n) = target else {
        return None;
    };
    let bare = match n.rsplit_once('.') {
        Some((s, b)) if s.trim_matches('"').eq_ignore_ascii_case("pg_catalog") => b,
        Some(_) => return None,
        None if spg_sql::namespace::is_qualified(n) => {
            let s = spg_sql::namespace::schema_of(n);
            (s.is_empty() || s.eq_ignore_ascii_case("pg_catalog"))
                .then(|| spg_sql::namespace::bare_of(n))?
        }
        None => n,
    };
    crate::conversions::type_name_to_data_type(bare.trim_matches('"'))
        .filter(|t| matches!(t, DataType::Range(_) | DataType::Multirange(_)))
}

/// Whether `expr` is an oid, which a value holds as a bigint: a cast to
/// oid or a column of that type.
fn written_oid(expr: &Expr, columns: &[ColumnSchema]) -> bool {
    match expr {
        Expr::Cast {
            target: CastTarget::Named(n),
            ..
        } => n.eq_ignore_ascii_case("oid"),
        Expr::Column(c) => columns
            .iter()
            .find(|col| col.name == c.name)
            .is_some_and(|col| col.ty == DataType::Oid),
        _ => false,
    }
}

/// A character type other than text, with or without a length.
pub(super) fn is_character(target: &CastTarget) -> bool {
    let CastTarget::Named(n) = target else {
        return false;
    };
    let base = n.split('(').next().unwrap_or(n).trim();
    [
        "varchar",
        "character varying",
        "char",
        "character",
        "bpchar",
    ]
    .iter()
    .any(|k| base.eq_ignore_ascii_case(k))
}
