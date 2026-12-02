//! Casts, intervals and the function names MySQL writes for others.

use alloc::string::String;
use core::fmt::Write;

use spg_sql::ast::{CastTarget, Expr, Literal};
use spg_storage::ColumnSchema;

use super::write_expr;

/// The type as `CAST(… AS …)` writes it; `None` for one MySQL has not.
fn target_text(target: &CastTarget) -> Option<String> {
    let named = match target {
        CastTarget::Text => "char charset utf8mb4",
        CastTarget::Int | CastTarget::BigInt => "signed",
        CastTarget::Float => "double",
        CastTarget::Date => "date",
        CastTarget::Timestamp => "datetime",
        CastTarget::Json | CastTarget::Jsonb => "json",
        CastTarget::Bytea => "char charset binary",
        CastTarget::Named(n) => return named_text(n),
        _ => return None,
    };
    Some(named.into())
}

fn named_text(name: &str) -> Option<String> {
    let name = name.to_ascii_lowercase();
    let (base, len) = match name.split_once('(') {
        Some((b, rest)) => (b.trim(), alloc::format!("({rest}")),
        None => (name.trim(), String::new()),
    };
    let len = len.replace(' ', "");
    Some(match base {
        "signed" | "unsigned" | "double" | "float" | "json" | "date" | "year" => base.into(),
        "datetime" | "time" => alloc::format!("{base}{len}"),
        "timestamp" => alloc::format!("datetime{len}"),
        "real" => "float".into(),
        "decimal" | "numeric" | "dec" => match len.as_str() {
            "" => "decimal(10,0)".into(),
            l if l.contains(',') => alloc::format!("decimal{l}"),
            l => alloc::format!("decimal({},0)", l.trim_matches(['(', ')'])),
        },
        "char" | "nchar" | "varchar" => alloc::format!("char{len} charset utf8mb4"),
        "binary" => alloc::format!("char{len} charset binary"),
        _ => return None,
    })
}

pub(super) fn cast(out: &mut String, e: &Expr, target: &CastTarget, cols: &[ColumnSchema]) {
    if let (Expr::Literal(Literal::String(s)), CastTarget::Bytea) = (e, target)
        && let Some(hex) = s.strip_prefix("\\x")
    {
        let _ = write!(out, "0x{}", hex.to_ascii_uppercase());
        return;
    }
    if let (Expr::Literal(Literal::String(s)), CastTarget::Interval) = (e, target) {
        return interval(out, s);
    }
    let Some(text) = target_text(target) else {
        return write_expr(out, e, cols);
    };
    out.push_str("cast(");
    write_expr(out, e, cols);
    let _ = write!(out, " as {text})");
}

/// `interval 1 day`, of the text an interval literal keeps.
pub(super) fn interval(out: &mut String, text: &str) {
    let mut words = text.split_whitespace();
    let (Some(n), Some(unit), None) = (words.next(), words.next(), words.next()) else {
        let _ = write!(out, "interval '{text}'");
        return;
    };
    let unit = unit.to_ascii_lowercase();
    let _ = write!(
        out,
        "interval {n} {}",
        unit.strip_suffix('s').unwrap_or(&unit)
    );
}

/// The units of `make_interval`'s arguments, which `INTERVAL a HOUR` is kept as.
const UNITS: [&str; 7] = ["year", "month", "week", "day", "hour", "minute", "second"];

/// A call MySQL writes in another form than `name(…)`; whether it is one.
pub(super) fn special(out: &mut String, name: &str, args: &[Expr], cols: &[ColumnSchema]) -> bool {
    let two = |out: &mut String, a: &Expr, op: &str, b: &Expr| {
        out.push('(');
        write_expr(out, a, cols);
        let _ = write!(out, " {op} ");
        write_expr(out, b, cols);
        out.push(')');
    };
    match (name.to_ascii_lowercase().as_str(), args) {
        ("date_add" | "adddate", [a, b]) => two(out, a, "+", b),
        ("date_sub" | "subdate", [a, b]) => two(out, a, "-", b),
        ("mod", [a, b]) => two(out, a, "%", b),
        ("date", [a]) => cast(out, a, &CastTarget::Date, cols),
        ("btrim", [a]) => trim(out, "", None, a, cols),
        ("btrim", [a, b]) => trim(out, "both ", Some(b), a, cols),
        ("ltrim", [a, b]) => trim(out, "leading ", Some(b), a, cols),
        ("rtrim", [a, b]) => trim(out, "trailing ", Some(b), a, cols),
        ("position", [a, b]) => {
            out.push_str("locate(");
            super::list(out, &[b.clone(), a.clone()], cols);
            out.push(')');
        }
        ("make_interval", all) => {
            let zero = |e: &Expr| matches!(e, Expr::Literal(Literal::Integer(0)));
            let mut set = all.iter().zip(UNITS).filter(|(e, _)| !zero(e));
            let (Some((e, unit)), None) = (set.next(), set.next()) else {
                return false;
            };
            out.push_str("interval ");
            write_expr(out, e, cols);
            let _ = write!(out, " {unit}");
        }
        _ => return false,
    }
    true
}

fn trim(out: &mut String, side: &str, what: Option<&Expr>, of: &Expr, cols: &[ColumnSchema]) {
    let _ = write!(out, "trim({side}");
    if let Some(w) = what {
        write_expr(out, w, cols);
        out.push_str(" from ");
    }
    write_expr(out, of, cols);
    out.push(')');
}

pub(super) fn function(name: &str) -> String {
    let name = name.to_ascii_lowercase();
    match name.as_str() {
        "lcase" => "lower".into(),
        "ucase" => "upper".into(),
        "substring" | "mid" => "substr".into(),
        "day" => "dayofmonth".into(),
        "character_length" => "char_length".into(),
        "power" => "pow".into(),
        "ceiling" => "ceil".into(),
        "localtime" | "localtimestamp" | "current_timestamp" => "now".into(),
        "current_date" => "curdate".into(),
        "current_time" => "curtime".into(),
        _ => name,
    }
}

/// The characters a constant of a BLOB column was stored with.
pub(crate) fn blob_constant(e: &Expr, target: &CastTarget) -> Option<Expr> {
    let Expr::Literal(Literal::String(s)) = e else {
        return None;
    };
    let hex = (s.strip_prefix("\\x")).filter(|_| *target == CastTarget::Bytea)?;
    let bytes: Option<alloc::vec::Vec<u8>> = (0..hex.len() / 2)
        .map(|i| u8::from_str_radix(hex.get(2 * i..2 * i + 2)?, 16).ok())
        .collect();
    let text = String::from_utf8(bytes?).ok()?;
    Some(Expr::Literal(Literal::String(text)))
}
