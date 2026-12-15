use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{CastTarget, Expr, Literal};
use spg_storage::{DataType, Value};

use super::{Call, instr, like, replace, substr};
use crate::eval::{EvalContext, EvalError, find_column_pos};
use crate::mysql_derived::regexp_shape::number_width;

pub(super) fn call(
    name: &str,
    args: &[Value<'_>],
    expressions: &[Expr],
    ctx: &EvalContext<'_>,
) -> Option<Result<Value<'static>, EvalError>> {
    if let Some(value) = super::fixed::call(name, args, expressions, ctx) {
        return Some(value);
    }
    if let Err(error) = check(name, args, expressions, ctx) {
        return Some(Err(error));
    }
    match name {
        "regexp_like" => Some(Call::new(name, &arguments(args), false, ctx).and_then(|c| like(&c))),
        "regexp_instr" if matches!(args[0], Value::Bytes(_)) => {
            let args = arguments(args);
            Some(Call::new(name, &args, false, ctx).and_then(|c| instr(&c, &args)))
        }
        "regexp_substr" if matches!(args[0], Value::Bytes(_)) => Some(
            Call::new(name, &arguments(args), false, ctx)
                .and_then(|c| substr(&c))
                .map(bytes),
        ),
        "regexp_replace" if matches!(args[0], Value::Bytes(_)) => {
            let args = arguments(args);
            Some(
                Call::new(name, &args, false, ctx)
                    .and_then(|c| replace(&c, &args))
                    .map(bytes),
            )
        }
        _ => None,
    }
}

fn check(
    name: &str,
    args: &[Value<'_>],
    expressions: &[Expr],
    ctx: &EvalContext<'_>,
) -> Result<(), EvalError> {
    let string_count = if name == "regexp_replace" { 3 } else { 2 };
    let first_is_binary = matches!(args[0], Value::Bytes(_));
    for (index, arg) in args[1..string_count].iter().enumerate() {
        if first_is_binary != matches!(arg, Value::Bytes(_)) {
            let index = index + 1;
            let first = collation(&args[0], expressions.first(), ctx);
            let other = collation(arg, expressions.get(index), ctx);
            return Err(mixed_collations(name, first, other));
        }
    }
    Ok(())
}

fn collation<'a>(
    value: &Value<'_>,
    expression: Option<&'a Expr>,
    ctx: &'a EvalContext<'_>,
) -> &'a str {
    if matches!(value, Value::Bytes(_)) {
        return "binary";
    }
    match expression {
        Some(Expr::Collate { collation, .. }) => return collation,
        Some(Expr::Column(column)) => {
            if let Some(index) = find_column_pos(column, ctx)
                && number_width(&ctx.columns[index]).is_none()
            {
                return crate::system_catalog::mysql_collation_name(&ctx.columns[index]);
            }
        }
        _ => {}
    }
    connection_collation(ctx)
}

pub(super) fn check_declared(
    name: &str,
    expressions: &[Expr],
    ctx: &EvalContext<'_>,
) -> Result<(), EvalError> {
    let string_count = if name == "regexp_replace" { 3 } else { 2 };
    let Some([first, rest @ ..]) = expressions.get(..string_count) else {
        return Ok(());
    };
    let Some(first) = declared_collation(first, ctx) else {
        return Ok(());
    };
    for arg in rest {
        if let Some(other) = declared_collation(arg, ctx)
            && (first == "binary") != (other == "binary")
        {
            return Err(mixed_collations(name, first, other));
        }
    }
    Ok(())
}

fn declared_collation<'a>(arg: &'a Expr, ctx: &'a EvalContext<'_>) -> Option<&'a str> {
    match arg {
        Expr::Literal(Literal::String(_)) => Some(connection_collation(ctx)),
        Expr::Collate { collation, .. } => Some(collation),
        Expr::Cast { target, .. } => match target {
            CastTarget::Named(name)
                if name == "bytea" || name == "binary" || name.starts_with("binary(") =>
            {
                Some("binary")
            }
            CastTarget::Text => Some(connection_collation(ctx)),
            _ => None,
        },
        Expr::Column(column) => {
            let column = &ctx.columns[find_column_pos(column, ctx)?];
            // an integer column is read as text of the connection's collation
            if number_width(column).is_some() {
                Some(connection_collation(ctx))
            } else if column.ty == DataType::Bytes && column.mysql_binary.is_some_and(|b| !b.fixed)
            {
                Some("binary")
            } else if crate::system_catalog::mysql_is_character_type(column) {
                Some(crate::system_catalog::mysql_collation_name(column))
            } else {
                None
            }
        }
        _ => None,
    }
}

pub(super) fn connection_collation<'a>(ctx: &'a EvalContext<'_>) -> &'a str {
    ctx.engine
        .and_then(|engine| engine.session_param("collation_connection"))
        .unwrap_or(crate::collate::MYSQL_DEFAULT_CONNECTION_COLLATION)
}

pub(super) fn mixed_collations(name: &str, first: &str, other: &str) -> EvalError {
    EvalError::TypeMismatch {
        detail: alloc::format!(
            "Character set '{first}' cannot be used in conjunction with '{other}' in call to {name}."
        ),
    }
}

/// MySQL's latin1 is Windows-1252: what bytes 0x80 to 0x9f stand for. The
/// five Windows-1252 leaves unassigned stand for the control character of
/// their own number.
const HIGH: [char; 32] = [
    '\u{20ac}', '\u{81}', '\u{201a}', '\u{192}', '\u{201e}', '\u{2026}', '\u{2020}', '\u{2021}',
    '\u{2c6}', '\u{2030}', '\u{160}', '\u{2039}', '\u{152}', '\u{8d}', '\u{17d}', '\u{8f}',
    '\u{90}', '\u{2018}', '\u{2019}', '\u{201c}', '\u{201d}', '\u{2022}', '\u{2013}', '\u{2014}',
    '\u{2dc}', '\u{2122}', '\u{161}', '\u{203a}', '\u{153}', '\u{9d}', '\u{17e}', '\u{178}',
];

fn latin1_char(byte: u8) -> char {
    match byte {
        0x80..=0x9f => HIGH[usize::from(byte - 0x80)],
        _ => char::from(byte),
    }
}

/// `bytes` of MySQL's latin1 as text.
#[must_use]
pub fn latin1_text(bytes: &[u8]) -> String {
    bytes.iter().map(|&b| latin1_char(b)).collect()
}

fn latin1_byte(c: char) -> Option<u8> {
    match u8::try_from(c) {
        Ok(byte) if !(0x80..=0x9f).contains(&byte) => Some(byte),
        _ => (HIGH.iter().position(|&h| h == c)).and_then(|i| u8::try_from(0x80 + i).ok()),
    }
}

/// Back to one latin1 byte per character; a character a character string
/// gave that latin1 does not hold is `?`.
pub(super) fn bytes(value: Value<'static>) -> Value<'static> {
    match value {
        Value::Text(text) => Value::bytes(
            text.chars()
                .map(|c| latin1_byte(c).unwrap_or(b'?'))
                .collect::<Vec<u8>>(),
        ),
        other => other,
    }
}

/// Pass one character per input byte to the matcher, so each index counts bytes.
fn arguments(args: &[Value<'_>]) -> Vec<Value<'static>> {
    args.iter()
        .map(|arg| match arg {
            Value::Bytes(bytes) => Value::text(latin1_text(bytes)),
            other => other.clone().into_owned(),
        })
        .collect()
}
