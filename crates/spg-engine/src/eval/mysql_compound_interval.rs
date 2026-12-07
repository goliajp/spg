use spg_sql::ast::{BinOp, CastTarget, Expr, Literal, pretty_expr_mysql};
use spg_sql::mysql_interval::CompoundUnit;
use spg_storage::{ColumnSchema, DataType, IntervalKind, Row, Value};

use super::{EvalContext, EvalError, apply_binary_in, mysql_temporal_cmp};

pub(super) fn read_quantity(unit: CompoundUnit, quantity: &Value<'_>) -> Option<Value<'static>> {
    if unit.name() == "microsecond" {
        let rounded = match quantity {
            Value::Numeric {
                scaled,
                scale,
                kind: spg_storage::NumericKind::Finite,
            } => Some(crate::numeric::numeric_round_to_integer(*scaled, *scale)),
            Value::NumericBig(decimal) => decimal.round_to(0).to_i128(),
            Value::Real(value) => Some(super::math::f64_round_half_even(f64::from(*value)) as i128),
            Value::Float(value) => Some(super::math::f64_round_half_even(*value) as i128),
            _ => None,
        };
        if let Some(rounded) = rounded {
            return Some(interval_value((0, 0, i64::try_from(rounded).ok()?)));
        }
    }
    unit.read(&quantity_text(quantity)).map(interval_value)
}

fn interval_value((months, days, micros): (i32, i32, i64)) -> Value<'static> {
    Value::Interval {
        months,
        days,
        micros,
        kind: IntervalKind::Finite,
    }
}

fn quantity_text<'a>(quantity: &'a Value<'_>) -> alloc::borrow::Cow<'a, str> {
    match quantity {
        Value::Bytes(bytes) => alloc::string::String::from_utf8_lossy(bytes),
        value => alloc::borrow::Cow::Owned(super::value_to_text(value)),
    }
}

pub(super) fn is_compound_arithmetic(op: BinOp, lhs: &Expr, rhs: &Expr) -> bool {
    (matches!(op, BinOp::Add | BinOp::Sub) && CompoundUnit::in_expr(rhs).is_some())
        || (op == BinOp::Add && CompoundUnit::in_expr(lhs).is_some())
}

#[inline(never)]
pub(super) fn eval_binary(
    op: BinOp,
    lhs: &Expr,
    rhs: &Expr,
    row: &Row<'static>,
    ctx: &EvalContext<'_>,
) -> Result<Value<'static>, EvalError> {
    let (left, right) = if op == BinOp::Add
        && let Some(unit) = CompoundUnit::in_expr(lhs)
    {
        eval_left_add_operands(unit, lhs, rhs, row, ctx)?
    } else {
        let left = super::eval_expr(lhs, row, ctx)?;
        let right = eval_operand(op, (lhs, &left), rhs, row, ctx)?;
        (left, right)
    };
    if let Some(value) = super::tstz_interval_hook(op, lhs, rhs, &left, &right, ctx)? {
        return Ok(value);
    }
    super::mysql_operands::interval_apply(op, lhs, rhs, left, right, ctx)
}

pub(super) fn eval_call_arguments(
    name: &str,
    args: &[Expr],
    row: &Row<'static>,
    ctx: &EvalContext<'_>,
) -> Result<alloc::vec::Vec<Value<'static>>, EvalError> {
    match args {
        [base, interval] if let Some(op) = date_call_operator(name) => {
            let value = super::eval_expr(base, row, ctx)?;
            let operand = eval_operand(op, (base, &value), interval, row, ctx)?;
            Ok(alloc::vec![value, operand])
        }
        _ => args
            .iter()
            .map(|arg| super::eval_expr(arg, row, ctx))
            .collect(),
    }
}

fn eval_operand(
    op: BinOp,
    base: (&Expr, &Value<'_>),
    interval: &Expr,
    row: &Row<'static>,
    ctx: &EvalContext<'_>,
) -> Result<Value<'static>, EvalError> {
    let Some(unit) = CompoundUnit::in_expr(interval) else {
        return super::eval_expr(interval, row, ctx);
    };
    let (value, malformed) = read_operand(unit, interval, row, ctx)?;
    if malformed {
        warn_malformed(op, base, interval, unit, ctx);
    }
    Ok(value)
}

fn eval_left_add_operands(
    unit: CompoundUnit,
    interval: &Expr,
    base: &Expr,
    row: &Row<'static>,
    ctx: &EvalContext<'_>,
) -> Result<(Value<'static>, Value<'static>), EvalError> {
    let (interval_value, malformed) = read_operand(unit, interval, row, ctx)?;
    let base_value = super::eval_expr(base, row, ctx)?;
    if malformed {
        warn_malformed(BinOp::Add, (base, &base_value), interval, unit, ctx);
    }
    Ok((interval_value, base_value))
}

fn read_operand(
    unit: CompoundUnit,
    interval: &Expr,
    row: &Row<'static>,
    ctx: &EvalContext<'_>,
) -> Result<(Value<'static>, bool), EvalError> {
    let Expr::FunctionCall { args, .. } = interval else {
        unreachable!("the compound unit comes from the interval constructor");
    };
    let quantity = super::eval_expr(&args[0], row, ctx)?;
    Ok(if quantity.is_null() {
        (Value::Null, false)
    } else if let Some(interval) = read_quantity(unit, &quantity) {
        (interval, false)
    } else {
        let text = quantity_text(&quantity);
        (
            Value::Null,
            unit.has_excess_fields(&text) || unit.has_overflowing_fields(&text),
        )
    })
}

fn warn_malformed(
    op: BinOp,
    base: (&Expr, &Value<'_>),
    interval: &Expr,
    unit: CompoundUnit,
    ctx: &EvalContext<'_>,
) {
    if ctx.typing_only {
        return;
    }
    let mut value = base.1.clone().into_owned();
    if super::mysql_operands::coerce_interval_base(&mut value) {
        return;
    }
    match value {
        Value::Timestamp(_) | Value::Timestamptz(_) => {}
        Value::Date(_) if unit.has_clock() => {}
        Value::Time(_) if unit.has_calendar() => {}
        _ => return,
    }
    let Expr::FunctionCall { args, .. } = interval else {
        unreachable!("the compound unit comes from the interval constructor");
    };
    let base = warning_operand(base.0, Some(&value), ctx);
    let quantity = warning_operand(&args[0], None, ctx);
    crate::mysql_truncation::note_warning(
        6527,
        &alloc::format!(
            "DATETIME value is out of range in '({base} {op} interval {quantity} {})'",
            unit.name()
        ),
    );
}

fn warning_operand(
    expr: &Expr,
    value: Option<&Value<'_>>,
    ctx: &EvalContext<'_>,
) -> alloc::string::String {
    match (expr, value) {
        (
            Expr::Literal(Literal::Timestamp { .. })
            | Expr::Cast {
                target: CastTarget::Timestamp,
                ..
            },
            Some(Value::Timestamp(micros)),
        ) if super::compiled::constant_expr(expr) => {
            alloc::format!("TIMESTAMP'{}'", super::format_timestamp(*micros))
        }
        (
            Expr::Literal(Literal::Date { .. })
            | Expr::Cast {
                target: CastTarget::Date,
                ..
            },
            Some(Value::Date(days)),
        ) if super::compiled::constant_expr(expr) => {
            alloc::format!("DATE'{}'", super::format_date(*days))
        }
        (_, Some(Value::Time(time))) if super::compiled::constant_expr(expr) => {
            alloc::format!("TIME'{}'", super::format_time(*time))
        }
        (Expr::Column(c), _)
            if let Some(table) = c.qualifier.as_deref().or(ctx.table_alias)
                && let Some(engine) = ctx.engine =>
        {
            use crate::show::column_text::name as mysql_quote;
            let db = mysql_quote(&engine.mysql_schema_name());
            let table = mysql_quote(table);
            let col = mysql_quote(&c.name);
            alloc::format!("{db}.{table}.{col}")
        }
        _ => pretty_expr_mysql(expr),
    }
}

pub(super) fn apply(
    op: BinOp,
    expr: &Expr,
    interval_expr: &Expr,
    base: &mut Value<'static>,
    interval: &Value<'static>,
    ctx: &EvalContext<'_>,
) -> Option<Result<Value<'static>, EvalError>> {
    let compound = CompoundUnit::in_expr(interval_expr);
    let Value::Interval {
        months,
        days,
        micros,
        ..
    } = interval
    else {
        return None;
    };
    match base {
        Value::Date(days) if compound.is_some_and(CompoundUnit::has_clock) => {
            *base = Value::Timestamp(crate::conversions::date_days_to_micros(*days));
            None
        }
        Value::Time(time) if *months != 0 || *days != 0 || calendar(interval_expr) => {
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
                if !ctx.typing_only {
                    note_time_overflow(op, expr, *time, interval_expr);
                }
                return Some(Ok(Value::Null));
            }
            let us = i64::try_from(shifted).expect("bounded by the TIME range");
            Some(Ok(Value::Time(us)))
        }
        _ => None,
    }
}

pub(crate) fn date_call_operator(name: &str) -> Option<BinOp> {
    if ["date_add", "adddate"]
        .iter()
        .any(|f| name.eq_ignore_ascii_case(f))
    {
        Some(BinOp::Add)
    } else if ["date_sub", "subdate"]
        .iter()
        .any(|f| name.eq_ignore_ascii_case(f))
    {
        Some(BinOp::Sub)
    } else {
        None
    }
}

fn calendar(expr: &Expr) -> bool {
    if let Some(unit) = CompoundUnit::in_expr(expr) {
        return unit.has_calendar();
    }
    match expr {
        Expr::Literal(Literal::Interval {
            text, months, days, ..
        }) => {
            *months != 0
                || *days != 0
                || matches!(
                    text.split_ascii_whitespace().last(),
                    Some("day" | "week" | "month" | "quarter" | "year")
                )
        }
        Expr::FunctionCall { name, args, .. } if name == "make_interval" => args
            .iter()
            .take(4)
            .any(|arg| !matches!(arg, Expr::Literal(Literal::Integer(0)))),
        _ => false,
    }
}

fn interval_operand(expr: &Expr) -> bool {
    match expr {
        Expr::Literal(Literal::Interval { .. }) => true,
        Expr::FunctionCall { name, .. } => {
            name == "make_interval" || name == spg_sql::mysql_interval::CONSTRUCTOR
        }
        _ => false,
    }
}

pub(crate) fn is_date_arithmetic(expr: &Expr) -> bool {
    match expr {
        Expr::FunctionCall { name, .. } => date_call_operator(name).is_some(),
        Expr::Binary {
            lhs,
            rhs,
            op: BinOp::Add,
        } => interval_operand(lhs) || interval_operand(rhs),
        Expr::Binary {
            rhs,
            op: BinOp::Sub,
            ..
        } => interval_operand(rhs),
        _ => false,
    }
}

fn simple_interval_fsp(interval: &Expr) -> u8 {
    match interval {
        Expr::Literal(Literal::Interval { text, micros, .. })
            if text.ends_with(" microsecond") || micros % 1_000_000 != 0 =>
        {
            6
        }
        Expr::FunctionCall { name, args, .. } if name == "make_interval" => match args.get(6) {
            Some(Expr::Literal(Literal::Numeric { scale: 1.., .. })) => 6,
            _ => 0,
        },
        _ => 0,
    }
}

pub(crate) fn time_result(expr: &Expr, columns: &[ColumnSchema]) -> Option<(DataType, u8)> {
    use crate::describe::describe_expr_type;

    let (base, interval, integer_days) = match expr {
        Expr::FunctionCall { name, args, .. } if date_call_operator(name).is_some() => {
            let [base, interval] = args.as_slice() else {
                return None;
            };
            let short =
                name.eq_ignore_ascii_case("adddate") || name.eq_ignore_ascii_case("subdate");
            let days = short
                && matches!(
                    describe_expr_type(interval, columns),
                    Some(DataType::SmallInt | DataType::Int | DataType::BigInt)
                );
            (base, interval, days)
        }
        Expr::Binary {
            lhs,
            rhs,
            op: BinOp::Add | BinOp::Sub,
        } if interval_operand(rhs) => (lhs.as_ref(), rhs.as_ref(), false),
        Expr::Binary {
            lhs,
            rhs,
            op: BinOp::Add,
        } if interval_operand(lhs) => (rhs.as_ref(), lhs.as_ref(), false),
        _ => return None,
    };
    if describe_expr_type(base, columns) != Some(DataType::Time) {
        return None;
    }
    let ty = if integer_days || calendar(interval) {
        DataType::Timestamp
    } else {
        DataType::Time
    };
    let fsp = super::expr_mysql_fsp(base, columns).unwrap_or(0);
    let interval_fsp = CompoundUnit::in_expr(interval)
        .map_or_else(|| simple_interval_fsp(interval), CompoundUnit::fsp);
    Some((ty, fsp.max(interval_fsp)))
}

fn note_time_overflow(op: BinOp, base: &Expr, time: i64, interval: &Expr) {
    let base = if super::compiled::constant_expr(base) {
        alloc::format!("TIME'{}'", super::format_time(time))
    } else {
        pretty_expr_mysql(base)
    };
    let interval = if let Some(unit) = CompoundUnit::in_expr(interval)
        && let Expr::FunctionCall { args, .. } = interval
    {
        alloc::format!("interval {} {}", pretty_expr_mysql(&args[0]), unit.name())
    } else if let Expr::Literal(Literal::Interval { text, .. }) = interval {
        alloc::format!("interval {text}")
    } else {
        pretty_expr_mysql(interval)
    };
    crate::mysql_truncation::note_warning(
        6527,
        &alloc::format!("TIME value is out of range in '({base} {op} {interval})'"),
    );
}
