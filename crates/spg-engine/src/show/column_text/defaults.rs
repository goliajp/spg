//! A column's DEFAULT as MySQL writes it.

use alloc::string::String;

use spg_sql::ast::{CastTarget, Expr, Literal};
use spg_storage::{ColumnSchema, DataType, Value};

use super::{escaped, shown};
use crate::conversions::hex_digit;

/// What a column's DEFAULT is.
pub(crate) enum Default {
    None,
    /// CURRENT_TIMESTAMP, with the column's fractional digits.
    Now(String),
    /// An expression, as MySQL writes it.
    Expr(String),
    /// A constant as a statement writes it, and as SHOW COLUMNS does.
    Constant(String, String),
}

fn is_now(text: &str) -> bool {
    let t = text.trim().to_ascii_lowercase();
    let head = t.split('(').next().unwrap_or("");
    matches!(
        head,
        "current_timestamp" | "now" | "localtimestamp" | "localtime"
    ) && !t.contains([' ', '+', '-'])
}

pub(super) fn now(col: &ColumnSchema) -> String {
    match col.mysql_fsp {
        Some(n) if n > 0 => alloc::format!("CURRENT_TIMESTAMP({n})"),
        _ => "CURRENT_TIMESTAMP".into(),
    }
}

pub(crate) fn default(col: &ColumnSchema) -> Default {
    if col.auto_increment || col.generated_stored_expr.is_some() {
        return Default::None;
    }
    let runtime = col.runtime_default.as_deref();
    let written = col.mysql.as_ref().is_some_and(|m| m.expr_default);
    if !written && runtime.is_some_and(is_now) {
        return Default::Now(now(col));
    }
    if runtime.is_some() || written {
        let text = (col.default_text.as_deref()).or(runtime).unwrap_or("");
        return Default::Expr(expression(text));
    }
    match &col.default {
        None | Some(Value::Null) => Default::None,
        Some(v) => constant(v, col),
    }
}

/// A stored expression's text as MySQL writes it; a string constant was
/// stored with a cast to the column's type.
fn expression(text: &str) -> String {
    let Ok(e) = spg_sql::parser::parse_expression(text) else {
        return text.into();
    };
    let e = match e {
        Expr::Cast { expr, target }
            if crate::mysql_expr_text::blob_constant(&expr, &target).is_some() =>
        {
            crate::mysql_expr_text::blob_constant(&expr, &target).unwrap_or(*expr)
        }
        Expr::Cast { expr, target }
            if matches!(*expr, Expr::Literal(Literal::String(_)))
                && !matches!(target, CastTarget::Date) =>
        {
            *expr
        }
        e => e,
    };
    crate::mysql_expr_text::render(&e, &[])
}

fn constant(v: &Value<'static>, col: &ColumnSchema) -> Default {
    if let Value::Bytes(b) = v {
        let mut b = b.to_vec();
        if let Some(m) = col.mysql_binary.as_ref().filter(|m| m.fixed) {
            b.resize(b.len().max(m.len as usize), 0);
        }
        let shown = b.split(|x| *x == 0).next().unwrap_or(&b);
        let text = match core::str::from_utf8(&b) {
            Ok(s) => escaped(s),
            Err(_) => alloc::format!("0x{}", hex(&b)),
        };
        return Default::Constant(text, alloc::format!("0x{}", hex(shown)));
    }
    let shown = shown(v, col);
    if matches!(col.ty, DataType::Bit(_)) {
        let bits = alloc::format!("b'{}'", shown.trim_start_matches('0'));
        return Default::Constant(bits.clone(), bits);
    }
    Default::Constant(escaped(&shown), shown)
}

/// `bytes` in capital hexadecimal digits.
fn hex(bytes: &[u8]) -> String {
    (bytes.iter())
        .flat_map(|b| [hex_digit(b >> 4), hex_digit(b & 15)])
        .map(|c| c.to_ascii_uppercase())
        .collect()
}
