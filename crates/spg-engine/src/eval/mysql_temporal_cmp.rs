use core::cmp::Ordering;

use spg_sql::ast::{BinOp, Expr};
use spg_storage::{DataType, Value};

use super::{EvalContext, EvalError, binop, mysql_dates, resolve};

pub(crate) fn mixed_types(a: DataType, b: DataType) -> bool {
    use DataType as D;
    let temporal = |t| matches!(t, D::Date | D::Timestamp | D::Time);
    let string = |t| matches!(t, D::Text | D::Varchar(_) | D::Char(_) | D::Bytes);
    (temporal(a) && string(b)) || (string(a) && temporal(b))
}

pub(super) fn mixed_exprs(lhs: &Expr, rhs: &Expr, ctx: &EvalContext<'_>) -> bool {
    let ty = |expr: &Expr| {
        if let Expr::Column(c) = expr
            && let Some(pos) = resolve::find_column_pos(c, ctx)
        {
            return Some(ctx.columns[pos].ty);
        }
        crate::describe::describe_expr_type(expr, ctx.columns)
    };
    ty(lhs).zip(ty(rhs)).is_some_and(|(a, b)| mixed_types(a, b))
}

#[inline(never)]
pub(super) fn compare(
    op: BinOp,
    lhs: &Expr,
    rhs: &Expr,
    left: &Value<'_>,
    right: &Value<'_>,
    ctx: &EvalContext<'_>,
) -> Option<Result<Value<'static>, EvalError>> {
    let (value, expr, string, swapped) = match (left, right) {
        (value @ (Value::Date(_) | Value::Timestamp(_) | Value::Time(_)), string) => {
            (value, lhs, string, false)
        }
        (string, value @ (Value::Date(_) | Value::Timestamp(_) | Value::Time(_))) => {
            (value, rhs, string, true)
        }
        _ => return None,
    };
    let text = match string {
        Value::Text(s) => s,
        Value::BpChar(s) => s.trim_end_matches(' '),
        Value::Bytes(b) => core::str::from_utf8(b).unwrap_or_default(),
        _ => return None,
    };
    let result = if matches!(value, Value::Time(_)) {
        let fsp = match expr {
            Expr::Column(c) => {
                resolve::find_column_pos(c, ctx).and_then(|p| ctx.columns[p].mysql_fsp)
            }
            _ => super::expr_mysql_fsp(expr, ctx.columns),
        };
        let rendered = crate::show::column_text::fractional(value, fsp.unwrap_or(0));
        let order = rendered.as_str().cmp(text);
        Ok(if swapped { order.reverse() } else { order })
    } else {
        compare_date(value, text).map(|order| if swapped { order.reverse() } else { order })
    };
    Some(result.and_then(|order| binop::cmp_result(op, order)))
}

fn compare_date(value: &Value<'_>, text: &str) -> Result<Ordering, EvalError> {
    const DAY: i64 = 86_400_000_000;
    let parsed = mysql_dates::whole(text);
    if parsed.as_ref().is_none_or(|(_, cut)| *cut) {
        if matches!(value, Value::Date(_)) || parsed.is_some() {
            crate::mysql_truncation::note_message(alloc::format!(
                "Truncated incorrect date value: '{text}'"
            ));
        } else {
            crate::mysql_truncation::note_datetime(text);
        }
        crate::mysql_truncation::check()?;
    }
    Ok(match (value, parsed.map(|(parsed, _)| parsed)) {
        (Value::Date(a), Some(Value::Date(b))) => a.cmp(&b),
        (Value::Date(a), Some(Value::Timestamp(b))) => i64::from(*a).cmp(&b.div_euclid(DAY)),
        (Value::Timestamp(a), Some(Value::Date(b))) => a.cmp(&(i64::from(b) * DAY)),
        (Value::Timestamp(a), Some(Value::Timestamp(b))) => a.cmp(&b),
        _ => Ordering::Greater,
    })
}
