//! The MySQL reading of a value where a truth value is taken: the
//! connectives `AND` / `OR` / `XOR`, `NOT`, and the test every predicate
//! position applies.

use alloc::string::ToString;
use spg_sql::ast::{BinOp, Expr};
use spg_storage::{Row, Value};

use super::{EvalContext, EvalError, apply_binary, eval_expr, mysql_number_of};

/// v7.39 (round 346, M1) — the MySQL reading of `AND` / `OR`, out-of-line
/// so it costs `eval_expr` no frame (see the round-305 frame cliff).
#[inline(never)]
pub(super) fn eval_mysql_connective(
    lhs: &Expr,
    op: BinOp,
    rhs: &Expr,
    row: &Row<'static>,
    ctx: &EvalContext<'_>,
) -> Result<Value<'static>, EvalError> {
    let l = as_mysql_truth(eval_expr(lhs, row, ctx)?)?;
    let r = as_mysql_truth(eval_expr(rhs, row, ctx)?)?;
    apply_mysql_connective(op, l, r)
}

/// v7.39 (round 407) — apply a MySQL logical connective (`AND` / `OR` / `XOR`) to two operands
/// already reduced to truth values (`Bool` or `Null`). AND / OR reuse the dialect-blind
/// `apply_binary`; `XOR` is MySQL-only (no `apply_binary` arm) and computed here: NULL on either
/// side yields NULL, otherwise the exclusive-or of the two truth values.
pub(crate) fn apply_mysql_connective(
    op: BinOp,
    l: Value<'static>,
    r: Value<'static>,
) -> Result<Value<'static>, EvalError> {
    if op == BinOp::LogicalXor {
        return Ok(match (&l, &r) {
            (Value::Bool(a), Value::Bool(b)) => Value::Bool(a != b),
            _ => Value::Null,
        });
    }
    apply_binary(op, l, r)
}

#[inline(never)]
pub(crate) fn as_mysql_truth(v: Value<'static>) -> Result<Value<'static>, EvalError> {
    Ok(match v {
        Value::Null => Value::Null,
        other => Value::Bool(predicate_is_true(&other, "AND", true)?),
    })
}

/// The MySQL reading of `NOT`, likewise out-of-line.
#[inline(never)]
pub(super) fn mysql_not(v: &Value<'_>) -> Result<Value<'static>, EvalError> {
    Ok(Value::Bool(!predicate_is_true(v, "NOT", true)?))
}

/// Whether a value in a position that wants a truth value (WHERE, CASE
/// WHEN, NOT, AND, OR, HAVING, ON) is true: MySQL takes a non-zero number
/// as true, PostgreSQL refuses a non-boolean; NULL is not true.
pub(crate) fn predicate_is_true(v: &Value<'_>, kw: &str, mysql: bool) -> Result<bool, EvalError> {
    match v {
        Value::Bool(b) => Ok(*b),
        Value::Null => Ok(false),
        _ if mysql => {
            let b = mysql_truthy(v);
            crate::mysql_truncation::check()?;
            Ok(b)
        }
        // PG resolves a bare literal in this position through boolean
        // INPUT, so `CASE WHEN 'true'` is legal and `'abc'` is not.
        Value::Text(t) => match crate::eval::cast::cast_value(
            Value::text(t.to_string()),
            spg_sql::ast::CastTarget::Bool,
        )? {
            Value::Bool(b) => Ok(b),
            _ => Ok(false),
        },
        other => Err(EvalError::TypeMismatch {
            detail: alloc::format!(
                "argument of {kw} must be type boolean, not type {}",
                crate::eval::strings::pg_typeof_name(other)
            ),
        }),
    }
}

/// MariaDB 11's reading, measured: a number is true when it is not zero
/// (`-1` and `0.5` are both true); a string contributes its LEADING
/// number, so `'1abc'` is true while `'abc'` and `''` are false.
pub(super) fn mysql_truthy(v: &Value<'_>) -> bool {
    match v {
        Value::Bool(b) => *b,
        Value::Null => false,
        Value::SmallInt(n) => *n != 0,
        Value::Int(n) => *n != 0,
        Value::BigInt(n) => *n != 0,
        Value::Float(f) => *f != 0.0,
        Value::Real(f) => *f != 0.0,
        Value::Numeric { scaled, .. } => *scaled != 0,
        Value::Text(t) | Value::BpChar(t) => mysql_number_of(t) != Value::BigInt(0),
        // Everything else converts to a non-zero number in MariaDB (a
        // DATE reads as its YYYYMMDD digits, for one).
        _ => true,
    }
}

#[cfg(test)]
mod tests {
    use alloc::string::String;
    use alloc::vec;
    use spg_storage::{ColumnSchema, DataType, Row, Value};

    use crate::eval::EvalContext;
    use crate::eval::compiled::{compile_expr, eval_compiled_pred};

    fn run(sql: &str, mysql: bool) -> Result<bool, String> {
        let cols = [ColumnSchema::new("i", DataType::Int, true)];
        let mut ctx = EvalContext::new(&cols, None);
        ctx.mysql_dialect = mysql;
        let e = spg_sql::parser::parse_expression(sql).unwrap();
        let c = compile_expr(&e, &ctx);
        let row = Row::new(vec![Value::Int(5)]);
        eval_compiled_pred(&c, &row, &ctx, &mut vec![], mysql).map_err(|e| alloc::format!("{e}"))
    }

    #[test]
    fn compiled_pg_or_is_unchanged() {
        // the left is no boolean, so the right is still evaluated and refused
        let got = run("i OR no_such_fn()", false).unwrap_err();
        assert!(
            got.starts_with("type mismatch: function no_such_fn() does not exist"),
            "{got}"
        );
    }
}
