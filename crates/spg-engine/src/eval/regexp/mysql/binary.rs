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

/// Back to one byte per character; a character a character string gave
/// that no byte holds is `?`.
pub(super) fn bytes(value: Value<'static>) -> Value<'static> {
    match value {
        Value::Text(text) => Value::bytes(
            text.chars()
                .map(|c| u8::try_from(c).unwrap_or(b'?'))
                .collect::<Vec<u8>>(),
        ),
        other => other,
    }
}

/// Pass one character per input byte to the matcher, so each index counts bytes.
fn arguments(args: &[Value<'_>]) -> Vec<Value<'static>> {
    args.iter()
        .map(|arg| match arg {
            Value::Bytes(bytes) => Value::text(
                bytes
                    .iter()
                    .map(|&byte| char::from(byte))
                    .collect::<String>(),
            ),
            other => other.clone().into_owned(),
        })
        .collect()
}
