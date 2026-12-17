//! The `USING` options of RAISE besides ERRCODE, DETAIL and HINT: MESSAGE
//! gives the message, and the object fields (TABLE, COLUMN, CONSTRAINT,
//! SCHEMA, DATATYPE) ride after it for the wire and GET STACKED
//! DIAGNOSTICS to read.

use alloc::string::String;

use spg_sql::ast::{Expr, RaiseErrcode};
use spg_storage::Value;

use super::TriggerError;
use crate::eval::EvalError;

/// Whether the statement wrote a format string of its own, rather than a
/// condition name or SQLSTATE standing in as its message.
pub(super) fn has_format(message: &str, errcode: Option<&RaiseErrcode>) -> bool {
    let stands_in = matches!(errcode, Some(RaiseErrcode::State(c) | RaiseErrcode::Condition(c)) if c == message);
    !message.is_empty() && !stands_in
}

/// Evaluate `options` into `message`; an option written twice, or a MESSAGE
/// beside a format string, is PostgreSQL's 42601 when the statement runs.
pub(super) fn apply(
    options: &[(String, Expr)],
    format: bool,
    function: &str,
    eval: &mut impl FnMut(&Option<Expr>) -> Result<Option<String>, TriggerError>,
    message: &mut String,
) -> Result<(), TriggerError> {
    let mut named = String::new();
    let mut seen: alloc::vec::Vec<&str> = alloc::vec::Vec::new();
    for (name, e) in options {
        let again = seen.contains(&name.as_str())
            || matches!(name.as_str(), "errcode" | "detail" | "hint")
            || (name == "message" && format);
        if again {
            return Err(TriggerError::Sql {
                function: function.into(),
                sqlstate: alloc::borrow::Cow::Borrowed("42601"),
                message: alloc::format!(
                    "RAISE option already specified: {}",
                    name.to_ascii_uppercase()
                ),
            });
        }
        seen.push(name);
        let value = eval(&Some(e.clone()))?.unwrap_or_default();
        let code = match name.as_str() {
            "message" => {
                *message = value;
                continue;
            }
            "schema" => b's',
            "table" => b't',
            "column" => b'c',
            "datatype" => b'd',
            _ => b'n',
        };
        crate::error_fields::write_named(&mut named, code, &value);
    }
    message.push_str(&named);
    Ok(())
}

/// v7.12.6 — PG `%` format expansion for RAISE. Sequential
/// positional substitution; `%%` produces a literal `%`.
pub(super) fn format_raise_message(fmt: &str, args: &[String]) -> String {
    let mut out = String::with_capacity(fmt.len());
    let mut iter = args.iter();
    let mut chars = fmt.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '%' {
            match chars.peek() {
                Some('%') => {
                    out.push('%');
                    chars.next();
                }
                _ => {
                    if let Some(a) = iter.next() {
                        out.push_str(a);
                    } else {
                        // Unconsumed placeholder — PG emits an
                        // error here; we mirror by leaving the
                        // bare `%` so the message stays readable.
                        out.push('%');
                    }
                }
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// `v`, which a message shows the client; a zero date only MySQL's reads.
pub(super) fn told(v: Value<'static>) -> Result<Value<'static>, EvalError> {
    let mysql = crate::mysql_div_zero::active() || crate::replay_mode::active();
    crate::zero_dates::refuse_unless(mysql, core::slice::from_ref(&v))?;
    Ok(v)
}

/// A RAISE argument as PostgreSQL writes it into the message: the value's
/// text output, and `<NULL>` for a NULL.
pub(super) fn value_to_display_string(v: &Value) -> String {
    match v {
        Value::Null => String::from("<NULL>"),
        Value::Bool(b) => String::from(if *b { "t" } else { "f" }),
        v => crate::eval::value_to_text(v),
    }
}
