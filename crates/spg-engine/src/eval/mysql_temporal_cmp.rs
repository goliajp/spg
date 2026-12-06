use core::cmp::Ordering;

use spg_sql::ast::{BinOp, Expr};
use spg_storage::{DataType, Value};

use super::{EvalContext, EvalError, binop, mysql_dates, resolve};

const DAY: i64 = 86_400_000_000;

pub(crate) fn mixed_types(a: DataType, b: DataType) -> bool {
    use DataType as D;
    let temporal = |t| matches!(t, D::Date | D::Timestamp | D::Time);
    let string = |t| matches!(t, D::Text | D::Varchar(_) | D::Char(_) | D::Bytes);
    (temporal(a) && string(b))
        || (string(a) && temporal(b))
        || (temporal(a) && temporal(b) && a != b)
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
    ordering((lhs, rhs), (left, right), ctx)
        .map(|result| result.and_then(|order| binop::cmp_result(op, order)))
}

pub(super) fn ordering(
    (lhs, rhs): (&Expr, &Expr),
    (left, right): (&Value<'_>, &Value<'_>),
    ctx: &EvalContext<'_>,
) -> Option<Result<Ordering, EvalError>> {
    let (value, expr, string, other_expr, swapped) = match (left, right) {
        (value @ (Value::Date(_) | Value::Timestamp(_) | Value::Time(_)), string)
            if text(string).is_some() =>
        {
            (value, lhs, string, rhs, false)
        }
        (string, value @ (Value::Date(_) | Value::Timestamp(_) | Value::Time(_)))
            if text(string).is_some() =>
        {
            (value, rhs, string, lhs, true)
        }
        (Value::Time(time), Value::Date(_) | Value::Timestamp(_)) => {
            return Some(Ok(timestamp_against_date(
                on_current_date(*time, ctx),
                right,
            )));
        }
        (Value::Date(_) | Value::Timestamp(_), Value::Time(time)) => {
            return Some(Ok(timestamp_against_date(
                on_current_date(*time, ctx),
                left,
            )
            .reverse()));
        }
        _ => return None,
    };
    let text = text(string)?;
    let constant =
        super::compiled::constant_expr(other_expr) || matches!(other_expr, Expr::Placeholder(_));
    let result = match value {
        Value::Time(time) => Ok(compare_time(*time, expr, string, text, constant, ctx)),
        value => compare_date(value, expr, text, constant, ctx),
    };
    Some(result.map(|order| if swapped { order.reverse() } else { order }))
}

fn timestamp_against_date(timestamp: Value<'_>, other: &Value<'_>) -> Ordering {
    match (timestamp, other) {
        (Value::Timestamp(a), Value::Timestamp(b)) => a.cmp(b),
        (Value::Timestamp(a), Value::Date(b)) => a.cmp(&(i64::from(*b) * DAY)),
        _ => unreachable!("time was placed on the current date"),
    }
}

fn text<'a>(v: &'a Value<'_>) -> Option<&'a str> {
    match v {
        Value::Text(s) => Some(s),
        Value::BpChar(s) => Some(s.trim_end_matches(' ')),
        Value::Bytes(b) => Some(core::str::from_utf8(b).unwrap_or_default()),
        _ => None,
    }
}

pub(super) fn on_current_date(time: i64, ctx: &EvalContext<'_>) -> Value<'static> {
    let now = crate::clock::stmt_start_micros()
        .or_else(|| ctx.clock.map(|f| f()))
        .unwrap_or(0);
    let local = now + ctx.session_tz_offset_at(now);
    Value::Timestamp(local.div_euclid(DAY) * DAY + time)
}

fn compare_time(
    time: i64,
    expr: &Expr,
    string: &Value<'_>,
    text: &str,
    constant: bool,
    ctx: &EvalContext<'_>,
) -> Ordering {
    if constant {
        if let crate::mysql_time::Read::Exact(other) = crate::mysql_time::read_text(text) {
            return time.cmp(&other);
        }
        note_column_value("time", expr, text, ctx);
        return Ordering::Less;
    }
    let fsp = match expr {
        Expr::Column(c) => resolve::find_column_pos(c, ctx).and_then(|p| ctx.columns[p].mysql_fsp),
        _ => super::expr_mysql_fsp(expr, ctx.columns),
    };
    let rendered = crate::show::column_text::fractional(&Value::Time(time), fsp.unwrap_or(0));
    if let Value::Bytes(bytes) = string {
        return rendered.as_bytes().cmp(bytes);
    }
    rendered.as_str().cmp(text)
}

fn compare_date(
    value: &Value<'_>,
    expr: &Expr,
    text: &str,
    constant: bool,
    ctx: &EvalContext<'_>,
) -> Result<Ordering, EvalError> {
    let parsed = mysql_dates::whole(text);
    let date = matches!(value, Value::Date(_));
    if constant {
        let lower = if date { "date" } else { "datetime" };
        if parsed.as_ref().is_none_or(|(_, cut)| *cut) {
            note_column_value(lower, expr, text, ctx);
        }
        if parsed.is_none() {
            let upper = if date { "DATE" } else { "DATETIME" };
            let message = alloc::format!("Incorrect {upper} value: '{text}'");
            crate::mysql_truncation::note_error(1525, &message);
            return Err(EvalError::Raised {
                sqlstate: alloc::borrow::Cow::Borrowed("HY000"),
                message,
            });
        }
    } else if parsed.as_ref().is_none_or(|(_, cut)| *cut) {
        mysql_dates::note_bad_date(text, date || parsed.is_some());
        crate::mysql_truncation::check()?;
    }
    if parsed.is_some() {
        mysql_dates::note_delimiter(text);
    }
    Ok(match (value, parsed.map(|(parsed, _)| parsed)) {
        (Value::Date(a), Some(Value::Date(b))) => a.cmp(&b),
        (Value::Date(a), Some(Value::Timestamp(b))) if !constant => {
            i64::from(*a).cmp(&b.div_euclid(DAY))
        }
        (Value::Date(a), Some(Value::Timestamp(b))) => (i64::from(*a) * DAY).cmp(&b),
        (Value::Timestamp(a), Some(Value::Date(b))) => a.cmp(&(i64::from(b) * DAY)),
        (Value::Timestamp(a), Some(Value::Timestamp(b))) => a.cmp(&b),
        _ => Ordering::Greater,
    })
}

fn note_column_value(kind: &str, expr: &Expr, text: &str, ctx: &EvalContext<'_>) {
    if !ctx.typing_only
        && let Expr::Column(column) = expr
    {
        crate::mysql_truncation::note_warning(
            1292,
            &alloc::format!(
                "Incorrect {kind} value: '{text}' for column '{}' at row 1",
                column.name
            ),
        );
    }
}
