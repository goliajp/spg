//! regexp_substr and regexp_replace answered by the shape MySQL gives them
//! (`crate::mysql_derived::regexp_shape`): 3995 where MySQL raises it, and
//! a binary string matched byte by byte where it gives one. An integer
//! column is read as its digits.

use alloc::borrow::Cow;
use alloc::string::{String, ToString};
use alloc::vec::Vec;

use spg_sql::ast::{ColumnName, Expr, Literal};
use spg_storage::{ColumnSchema, Value};

use super::binary::{bytes, connection_collation, mixed_collations};
use super::{Call, check_beside_null, replace, substr};
use crate::eval::{EvalContext, EvalError, find_column_pos};
use crate::mysql_derived::regexp_shape::{Ctx, Outcome, shape};

/// The answer when the operands have a shape; else the arguments the other
/// paths take, an integer column's value as its digits.
pub(super) fn call<'a, 'v>(
    name: &str,
    args: &'a [Value<'v>],
    fold: bool,
    expressions: &[Expr],
    ctx: &EvalContext<'_>,
) -> Result<Result<Value<'static>, EvalError>, Cow<'a, [Value<'v>]>> {
    let column = |c: &ColumnName| -> Option<&ColumnSchema> {
        find_column_pos(c, ctx).map(|i| &ctx.columns[i])
    };
    let cx = Ctx {
        connection: connection_collation(ctx),
        column: &column,
    };
    let Some(shape) = shape(name, expressions, &cx) else {
        return Err(digits(name, args, expressions));
    };
    let binary = match shape.outcome {
        Outcome::Mismatch { first, other } => return Ok(Err(mixed_collations(name, first, other))),
        Outcome::Char { .. } => false,
        Outcome::Binary { .. } => true,
    };
    let strings = if shape.replace { 3 } else { 2 };
    let args: Vec<Value<'static>> = (args.iter().enumerate())
        .map(|(i, v)| match (v, expressions.get(i)) {
            _ if i >= strings => v.clone().into_owned(),
            (Value::Bytes(b), _) => byte_chars(b),
            // a literal beside a binary string is its UTF-8 bytes
            (Value::Text(t), Some(Expr::Literal(Literal::String(_)))) if binary => {
                byte_chars(t.as_bytes())
            }
            _ => number(v).unwrap_or_else(|| v.clone().into_owned()),
        })
        .collect();
    let fold = fold && !binary;
    if args.iter().any(Value::is_null) {
        return Ok(check_beside_null(name, &args, fold).map(|()| Value::Null));
    }
    let answer = Call::new(name, &args, fold, ctx).and_then(|c| {
        if shape.replace {
            replace(&c, &args)
        } else {
            substr(&c)
        }
    });
    Ok(if binary { answer.map(bytes) } else { answer })
}

/// `args` with each integer column among the string operands as its digits.
fn digits<'a, 'v>(name: &str, args: &'a [Value<'v>], expressions: &[Expr]) -> Cow<'a, [Value<'v>]> {
    let strings = match name {
        _ if name.eq_ignore_ascii_case("regexp_substr") => 2,
        _ if name.eq_ignore_ascii_case("regexp_replace") => 3,
        _ => 0,
    };
    let at = |i: usize| {
        i < strings
            && matches!(expressions.get(i), Some(Expr::Column(_)))
            && number(&args[i]).is_some()
    };
    if !(0..args.len()).any(at) {
        return Cow::Borrowed(args);
    }
    let read = |(i, v): (usize, &Value<'v>)| {
        if at(i) {
            number(v).unwrap_or_else(|| v.clone())
        } else {
            v.clone()
        }
    };
    Cow::Owned(args.iter().enumerate().map(read).collect())
}

fn number(v: &Value<'_>) -> Option<Value<'static>> {
    match v {
        Value::Int(n) => Some(Value::text(n.to_string())),
        Value::BigInt(n) => Some(Value::text(n.to_string())),
        _ => None,
    }
}

/// One character per byte, so the matcher counts bytes.
fn byte_chars(b: &[u8]) -> Value<'static> {
    Value::text(b.iter().map(|&c| char::from(c)).collect::<String>())
}

/// Before any row is read: 3995 where the shape is one, nothing more to
/// check where there is a shape, and `None` where there is none.
pub(super) fn declared(
    name: &str,
    expressions: &[Expr],
    ctx: &EvalContext<'_>,
) -> Option<Result<(), EvalError>> {
    let column = |c: &ColumnName| -> Option<&ColumnSchema> {
        find_column_pos(c, ctx).map(|i| &ctx.columns[i])
    };
    let cx = Ctx {
        connection: connection_collation(ctx),
        column: &column,
    };
    Some(match shape(name, expressions, &cx)?.outcome {
        Outcome::Mismatch { first, other } => Err(mixed_collations(name, first, other)),
        _ => Ok(()),
    })
}
