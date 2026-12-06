use core::cmp::Ordering;

use spg_sql::ast::{BinOp, Expr};
use spg_storage::{Row, Value};

use super::{EvalContext, EvalError, binop, eval_expr, mysql_operands, mysql_temporal_cmp};

pub(crate) fn eval(
    lhs: &[Expr],
    op: BinOp,
    rhs: &[Expr],
    row: &Row<'static>,
    ctx: &EvalContext<'_>,
) -> Result<Value<'static>, EvalError> {
    for (a, b) in lhs.iter().zip(rhs) {
        let (l, r) = (eval_expr(a, row, ctx)?, eval_expr(b, row, ctx)?);
        if l.is_null() || r.is_null() {
            return Ok(Value::Null);
        }
        let order = pair((a, b), (l, r), ctx)?;
        if order != Ordering::Equal {
            return binop::cmp_result(op, order);
        }
    }
    binop::cmp_result(op, Ordering::Equal)
}

fn pair(
    (a, b): (&Expr, &Expr),
    (l, r): (Value<'static>, Value<'static>),
    ctx: &EvalContext<'_>,
) -> Result<Ordering, EvalError> {
    if let Some(order) = mysql_temporal_cmp::ordering((a, b), (&l, &r), ctx) {
        return order;
    }
    let (l, r) = scalar_pair(l, r)?;
    let (l, r) = super::bpchar_text::fold_for_compare(BinOp::Lt, a, b, l, r, ctx);
    let compare = |op| {
        super::collation_use::compare_hook(op, a, b, &l, &r, ctx)
            .unwrap_or_else(|| binop::compare(op, &l, &r))
    };
    if matches!(compare(BinOp::Lt)?, Value::Bool(true)) {
        Ok(Ordering::Less)
    } else if matches!(compare(BinOp::Gt)?, Value::Bool(true)) {
        Ok(Ordering::Greater)
    } else {
        Ok(Ordering::Equal)
    }
}

fn scalar_pair(
    l: Value<'static>,
    r: Value<'static>,
) -> Result<(Value<'static>, Value<'static>), EvalError> {
    // row ordering reads YEAR as its stored number, even beside a constant
    let (l, r) = (as_number(l), as_number(r));
    let l = read_string(l, &r);
    let r = read_string(r, &l);
    let pair = mysql_operands::mysql_operand_reading_pair(BinOp::Lt, l, r);
    crate::mysql_truncation::check()?;
    Ok(pair)
}

fn as_number(value: Value<'static>) -> Value<'static> {
    match value {
        Value::Year(year) => Value::Int(i32::from(year)),
        Value::Bool(value) => Value::Int(i32::from(value)),
        v => v,
    }
}

fn read_string(value: Value<'static>, other: &Value<'_>) -> Value<'static> {
    if other.data_type().is_some_and(super::is_numeric_type) {
        match value {
            Value::Text(text) | Value::BpChar(text) => Value::Float(super::mysql_double_of(&text)),
            v => v,
        }
    } else {
        value
    }
}
