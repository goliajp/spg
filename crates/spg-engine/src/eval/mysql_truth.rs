//! The MySQL reading of a value where a truth value is taken: the
//! connectives `AND` / `OR` / `XOR`, `NOT`, and the test every predicate
//! position applies.

use alloc::string::ToString;
use spg_sql::ast::{BinOp, Expr};
use spg_storage::{DataType, Row, Value};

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
    if short_circuits(true) && decides(op, &l) {
        return Ok(l);
    }
    let r = as_mysql_truth(eval_expr(rhs, row, ctx)?)?;
    apply_mysql_connective(op, l, r)
}

/// MySQL leaves the right operand of `AND` / `OR` unread once the left
/// decides, so `1 OR last_insert_id(42)` sets nothing and a string column
/// there warns of nothing. A release before 9.2.0 read both sides, and a
/// statement it logged replays so.
fn short_circuits(mysql: bool) -> bool {
    mysql && !crate::replay_mode::older_release()
}

/// Whether `l`, a truth value, settles `l op …`: NULL settles nothing,
/// and `XOR` always needs both sides.
fn decides(op: BinOp, l: &Value<'_>) -> bool {
    matches!(
        (op, l),
        (BinOp::And, Value::Bool(false)) | (BinOp::Or, Value::Bool(true))
    )
}

/// The left operand of a compiled `AND` / `OR`, and whether it decides.
/// MySQL reads it as a truth value first, so `5 OR …` is decided too.
pub(crate) fn connective_left(
    op: BinOp,
    l: Value<'static>,
    ctx: &EvalContext<'_>,
) -> Result<(Value<'static>, bool), EvalError> {
    let l = if short_circuits(ctx.mysql_dialect) {
        as_mysql_truth(l)?
    } else {
        l
    };
    let decided = decides(op, &l);
    Ok((l, decided))
}

/// `l op r` once the right operand of a compiled `AND` / `OR` was read.
pub(crate) fn connective_join(
    op: BinOp,
    l: Value<'static>,
    r: Value<'static>,
    ctx: &EvalContext<'_>,
) -> Result<Value<'static>, EvalError> {
    let r = if short_circuits(ctx.mysql_dialect) {
        as_mysql_truth(r)?
    } else {
        r
    };
    apply_binary(op, l, r)
}

/// Whether the right operand of a compiled `AND` / `OR` may be read
/// eagerly, beside the left. In MySQL a string or binary column read as a
/// number warns, so an operand that reads one so waits for the left to decide.
pub(crate) fn eager_rhs(rhs: &Expr, ctx: &EvalContext<'_>) -> bool {
    !short_circuits(ctx.mysql_dialect) || !reads_string_as_number(rhs, true, ctx)
}

/// Whether `conjuncts` keep the order they are written in: in a MySQL
/// session one that reads a string column as a number warns, and MySQL
/// reads it only when the conjuncts written before it are true.
pub(crate) fn keeps_written_order(conjuncts: &[&Expr], ctx: &EvalContext<'_>) -> bool {
    short_circuits(ctx.mysql_dialect)
        && conjuncts
            .iter()
            .any(|e| reads_string_as_number(e, true, ctx))
}

/// Whether `e` reads a string or binary column as a number: compared with
/// or computed against an operand that is no string, or, when `truth`,
/// standing where a truth value is taken. A shape not named here counts
/// when it reads such a column anywhere.
fn reads_string_as_number(e: &Expr, truth: bool, ctx: &EvalContext<'_>) -> bool {
    let read = |e: &Expr| reads_string_as_number(e, false, ctx);
    match e {
        Expr::Literal(_) => false,
        Expr::Column(_) => truth && reads_string_column(e, ctx),
        Expr::Binary { lhs, op, rhs } => match op {
            BinOp::And | BinOp::Or | BinOp::LogicalXor => {
                reads_string_as_number(lhs, true, ctx) || reads_string_as_number(rhs, true, ctx)
            }
            BinOp::Eq
            | BinOp::NotEq
            | BinOp::IsDistinctFrom
            | BinOp::IsNotDistinctFrom
            | BinOp::Lt
            | BinOp::LtEq
            | BinOp::Gt
            | BinOp::GtEq => {
                let string_against = |a: &Expr, b: &Expr| {
                    matches!(a, Expr::Column(_))
                        && reads_string_column(a, ctx)
                        && !is_string(b, ctx)
                };
                string_against(lhs, rhs) || string_against(rhs, lhs) || read(lhs) || read(rhs)
            }
            BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div | BinOp::Mod | BinOp::IntDiv => {
                let string = |a: &Expr| matches!(a, Expr::Column(_)) && reads_string_column(a, ctx);
                string(lhs) || string(rhs) || read(lhs) || read(rhs)
            }
            _ => reads_string_column(e, ctx),
        },
        Expr::Unary {
            op: spg_sql::ast::UnOp::Not,
            expr,
        } => reads_string_as_number(expr, true, ctx),
        Expr::BoolTest {
            expr,
            value: Some(_),
            ..
        } => reads_string_as_number(expr, true, ctx),
        Expr::IsNull { expr, .. } => read(expr),
        Expr::Like { expr, pattern, .. } => read(expr) || read(pattern),
        _ => reads_string_column(e, ctx),
    }
}

/// Whether `e` is a string literal, NULL, or a string or binary column.
fn is_string(e: &Expr, ctx: &EvalContext<'_>) -> bool {
    match e {
        Expr::Literal(l) => matches!(
            l,
            spg_sql::ast::Literal::String(_) | spg_sql::ast::Literal::Null
        ),
        Expr::Column(_) => reads_string_column(e, ctx),
        _ => false,
    }
}

/// Whether `e` reads a string or binary column, or one this scope does not know.
fn reads_string_column(e: &Expr, ctx: &EvalContext<'_>) -> bool {
    let mut reads_string = false;
    crate::expr_analysis::visit_expr_columns_and_subqueries(
        e,
        &mut |c| {
            let col = super::compiled::compile_column_pos(c, ctx).and_then(|i| ctx.columns.get(i));
            reads_string |= col.is_none_or(|col| {
                matches!(
                    col.ty,
                    DataType::Text | DataType::Varchar(_) | DataType::Char(_) | DataType::Bytes
                )
            });
        },
        &mut |_| {},
    );
    reads_string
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
        Value::ZeroDate | Value::ZeroTimestamp => false,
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
    fn compiled_mysql_or_skips_a_failing_right() {
        assert_eq!(run("i > 1 OR no_such_fn()", true), Ok(true));
    }

    /// The left is a number, which MySQL reads as a truth value that decides.
    #[test]
    fn compiled_mysql_or_decides_on_a_number() {
        assert_eq!(run("i OR no_such_fn()", true), Ok(true));
        assert_eq!(run("i - 5 AND no_such_fn()", true), Ok(false));
    }

    fn eager(sql: &str) -> bool {
        let varchar = |n| ColumnSchema::new(n, DataType::Varchar(16), true);
        let cols = [
            ColumnSchema::new("i", DataType::Int, true),
            varchar("name"),
            varchar("city"),
            varchar("vc"),
        ];
        let mut ctx = EvalContext::new(&cols, None);
        ctx.mysql_dialect = true;
        let e = spg_sql::parser::parse_expression(sql).unwrap();
        let spg_sql::ast::Expr::Binary { rhs, .. } = &e else {
            panic!("{sql}");
        };
        super::eager_rhs(rhs, &ctx)
    }

    /// A string column compared with a string, tested for NULL or matched
    /// by LIKE is not read as a number, so it is read beside the left.
    #[test]
    fn a_string_compared_as_a_string_stays_eager() {
        assert!(eager("name = 'x' AND city = 'y'"));
        assert!(eager("i > 1 AND vc IS NULL"));
        assert!(eager("i > 1 OR vc LIKE 'a%'"));
        assert!(eager("i > 1 AND name = city"));
    }

    /// Read as a number it warns, so it waits for the left to decide.
    #[test]
    fn a_string_read_as_a_number_waits_for_the_left() {
        assert!(!eager("i > 1 AND vc = 1"));
        assert!(!eager("i > 1 AND vc"));
        assert!(!eager("i > 1 OR vc + 0 > i"));
        assert!(!eager("i > 1 AND NOT vc"));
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
