//! A fixed-length BINARY column meeting a character string in
//! `regexp_like` or `regexp_instr`: MySQL raises no 3995 and matches the
//! column's bytes, pad bytes included, one character per byte. A string
//! literal beside it becomes its bytes the same way; any other character
//! expression (a column, a function's result, a COLLATE) keeps its
//! characters. Case folds only under an explicit case-insensitive COLLATE.

use alloc::string::String;
use alloc::vec::Vec;

use spg_sql::ast::{Expr, Literal};
use spg_storage::Value;

use super::{Call, instr, like};
use crate::eval::{EvalContext, EvalError, find_column_pos};

/// The call's answer when one of its two string operands is a fixed-length
/// BINARY column and the other is a character string; `None` otherwise.
pub(super) fn call(
    name: &str,
    args: &[Value<'_>],
    expressions: &[Expr],
    ctx: &EvalContext<'_>,
) -> Option<Result<Value<'static>, EvalError>> {
    if name != "regexp_like" && name != "regexp_instr" {
        return None;
    }
    let operands = expressions.get(..2)?;
    let is_bytes = |v: &Value<'_>| matches!(v, Value::Bytes(_));
    if is_bytes(&args[0]) == is_bytes(&args[1])
        || !operands
            .iter()
            .zip(args)
            .any(|(expr, value)| is_bytes(value) && is_fixed_column(expr, ctx))
    {
        return None;
    }
    let fold = operands.iter().any(|expr| {
        matches!(expr, Expr::Collate { collation, .. } if crate::collate::folds_case(collation))
    });
    let args: Vec<Value<'static>> = args
        .iter()
        .enumerate()
        .map(|(index, arg)| match (arg, operands.get(index)) {
            (Value::Bytes(bytes), _) => byte_chars(bytes),
            (Value::Text(text), Some(Expr::Literal(Literal::String(_)))) => {
                byte_chars(text.as_bytes())
            }
            (other, _) => other.clone().into_owned(),
        })
        .collect();
    Some(Call::new(name, &args, fold, ctx).and_then(|c| match name {
        "regexp_like" => like(&c),
        _ => instr(&c, &args),
    }))
}

fn is_fixed_column(expr: &Expr, ctx: &EvalContext<'_>) -> bool {
    let Expr::Column(column) = expr else {
        return false;
    };
    find_column_pos(column, ctx)
        .is_some_and(|index| ctx.columns[index].mysql_binary.is_some_and(|b| b.fixed))
}

/// One character per byte, so the matcher's indexes count bytes.
fn byte_chars(bytes: &[u8]) -> Value<'static> {
    Value::text(
        bytes
            .iter()
            .map(|&byte| char::from(byte))
            .collect::<String>(),
    )
}
