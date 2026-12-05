use spg_sql::ast::{BinOp, Expr, pretty_expr_mysql};
use spg_sql::mysql_interval::CompoundUnit;
use spg_storage::Value;

use super::{EvalContext, EvalError, apply_binary_in, mysql_temporal_cmp};

pub(super) fn apply(
    op: BinOp,
    expr: &Expr,
    interval_expr: &Expr,
    base: &mut Value<'static>,
    interval: &Value<'static>,
    ctx: &EvalContext<'_>,
) -> Option<Result<Value<'static>, EvalError>> {
    let unit = CompoundUnit::in_expr(interval_expr)?;
    let Value::Interval { micros, .. } = interval else {
        return None;
    };
    match base {
        Value::Date(days) if unit.has_clock() => {
            *base = Value::Timestamp(crate::conversions::date_days_to_micros(*days));
            None
        }
        Value::Time(time) if unit.has_calendar() => {
            let base = mysql_temporal_cmp::on_current_date(*time, ctx);
            Some(apply_binary_in(op, base, interval.clone(), true))
        }
        Value::Time(time) => {
            let signed = if op == BinOp::Sub {
                -i128::from(*micros)
            } else {
                i128::from(*micros)
            };
            let shifted = i128::from(*time) + signed;
            if shifted.abs() > i128::from(crate::mysql_time::LIMIT) {
                note_time_overflow(op, expr, *time, interval_expr, unit);
                return Some(Ok(Value::Null));
            }
            let us = i64::try_from(shifted).expect("bounded by the TIME range");
            Some(Ok(Value::Time(us)))
        }
        _ => None,
    }
}

fn note_time_overflow(op: BinOp, base: &Expr, time: i64, interval: &Expr, unit: CompoundUnit) {
    let Expr::FunctionCall { args, .. } = interval else {
        unreachable!("compound intervals are calls")
    };
    let base = if super::compiled::constant_expr(base) {
        alloc::format!("TIME'{}'", super::format_time(time))
    } else {
        pretty_expr_mysql(base)
    };
    let qty = pretty_expr_mysql(&args[0]);
    crate::mysql_truncation::note_warning(
        6527,
        &alloc::format!(
            "TIME value is out of range in '({base} {op} interval {qty} {})'",
            unit.name()
        ),
    );
}
