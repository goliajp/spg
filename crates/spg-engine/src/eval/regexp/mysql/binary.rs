use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::Expr;
use spg_storage::Value;

use crate::eval::{EvalContext, EvalError, find_column_pos};

pub(super) fn check(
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
            return Err(EvalError::TypeMismatch {
                detail: alloc::format!(
                    "Character set '{first}' cannot be used in conjunction with '{other}' in call to {name}."
                ),
            });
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
            if let Some(index) = find_column_pos(column, ctx) {
                return crate::system_catalog::mysql_collation_name(&ctx.columns[index]);
            }
        }
        _ => {}
    }
    ctx.engine
        .and_then(|engine| engine.session_param("collation_connection"))
        .unwrap_or(crate::collate::MYSQL_DEFAULT_CONNECTION_COLLATION)
}

/// The existing byte-wise predicate passes one character per input byte to the matcher.
pub(super) fn arguments(args: &[Value<'_>]) -> Vec<Value<'static>> {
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
