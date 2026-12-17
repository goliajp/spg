//! What a function makes of a zero date or datetime (`0000-00-00`). In MySQL
//! its parts are 0, its text is its digits and nothing that counts days
//! takes it; in PostgreSQL it is an error. Measured on MySQL 9.7.

use alloc::string::String;
use alloc::vec::Vec;

use spg_storage::Value;

use super::{EvalContext, EvalError};
use crate::zero_dates::{is_zero, unrepresentable, zero_in};

const DAY: i64 = 86_400_000_000;

/// The week MySQL counts for year 0, month 0, day 0: its day number wraps.
const WEEK: &str = "613566757";

/// The functions that take any value and read no date from it.
const ANY: [&str; 5] = [
    "coalesce",
    "nullif",
    "num_nonnulls",
    "num_nulls",
    "pg_typeof",
];

/// `name` over `args`, one of them zero; `None` when the function's own
/// reading answers.
pub(super) fn call(
    name: &str,
    args: &[Value<'_>],
    ctx: &EvalContext<'_>,
) -> Option<Result<Value<'static>, EvalError>> {
    let zero = args.iter().find_map(zero_in)?;
    if !ctx.mysql_dialect || crate::zero_dates::refuses() {
        let refused = unrepresentable(zero, None, None).filter(|_| !ANY.contains(&name));
        return refused.map(Err);
    }
    if !args.iter().any(is_zero) {
        return None;
    }
    let first = args.first().is_some_and(is_zero);
    match name {
        "dayofweek" | "weekday" | "dayofyear" | "week" | "yearweek" | "weekofyear" | "to_days"
        | "to_seconds" | "dayname" | "monthname" | "adddate" | "subdate" | "date_add"
        | "date_sub" | "datediff" | "timestampdiff" | "timestampadd" | "convert_tz" => {
            Some(Ok(Value::Null))
        }
        "date" | "timestamp" if args.len() == 1 => Some(Ok(match crate::zero_dates::readable() {
            false => Value::Null,
            true if name == "date" => Value::ZeroDate,
            true => Value::ZeroTimestamp,
        })),
        "timestamp" | "addtime" | "subtime" if first => Some(Ok(Value::Null)),
        // a number compares with the 0 its digits spell
        "nullif" if args.iter().any(number) => {
            let equal = super::binop::compare(
                spg_sql::ast::BinOp::Eq,
                &digits(&args[0]),
                &digits(&args[1]),
            );
            Some(equal.map(|e| match e {
                Value::Bool(true) => Value::Null,
                _ => args[0].clone().into_owned(),
            }))
        }
        "last_day" => {
            crate::mysql_truncation::note_message(alloc::format!(
                "Truncated incorrect date value: '{}'",
                crate::zero_dates::text(&Value::ZeroDate)?
            ));
            Some(crate::mysql_truncation::check().map(|()| Value::Null))
        }
        "year" | "month" | "day" | "dayofmonth" | "quarter" | "hour" | "minute" | "second"
        | "microsecond" => Some(Ok(Value::Int(0))),
        "unix_timestamp" => Some(Ok(Value::BigInt(0))),
        "hex" => {
            let text = Value::text(crate::zero_dates::text(&args[0])?);
            Some(super::functions::apply_function(name, &[text], ctx))
        }
        "date_format" => Some(match args.get(1) {
            Some(Value::Text(f)) => Ok(formatted(f).map_or(Value::Null, Value::text)),
            Some(Value::Null) => Ok(Value::Null),
            _ => return None,
        }),
        // day 0, which is midnight 719528 days before 1970
        "timediff" => Some(again(name, args, ctx, || Value::Timestamp(-719_528 * DAY))),
        "addtime" | "subtime" | "time_to_sec" => Some(again(name, args, ctx, || Value::Time(0))),
        "time_format" => Some(again(name, args, ctx, || Value::Timestamp(0))),
        "abs" | "bin" | "ceil" | "ceiling" | "conv" | "floor" | "format" | "interval" | "mod"
        | "oct" | "pow" | "power" | "round" | "sec_to_time" | "sign" | "space" | "sqrt"
        | "truncate" => Some(again(name, args, ctx, || Value::BigInt(0))),
        _ => None,
    }
}

fn number(v: &Value<'_>) -> bool {
    v.data_type().is_some_and(super::is_numeric_type)
}

fn digits(v: &Value<'_>) -> Value<'static> {
    super::mysql_operands::temporal_number(v.clone().into_owned())
}

/// `name` with `zero` for each zero value.
fn again(
    name: &str,
    args: &[Value<'_>],
    ctx: &EvalContext<'_>,
    zero: fn() -> Value<'static>,
) -> Result<Value<'static>, EvalError> {
    let args: Vec<Value<'_>> = args
        .iter()
        .map(|a| if is_zero(a) { zero() } else { a.clone() })
        .collect();
    super::functions::apply_function(name, &args, ctx)
}

/// DATE_FORMAT of zero: NULL when it asks for the name or number of a
/// weekday, or the name of a month.
fn formatted(format: &str) -> Option<String> {
    let mut out = String::new();
    let mut rest = format.chars();
    while let Some(c) = rest.next() {
        let spec = match c {
            '%' => rest.next(),
            c => {
                out.push(c);
                continue;
            }
        };
        out.push_str(match spec {
            None => "%",
            Some('W' | 'a' | 'M' | 'b' | 'w') => return None,
            Some('Y' | 'X') => "0000",
            Some('x') => "0001",
            Some('y' | 'm' | 'd' | 'H' | 'i' | 's' | 'S') => "00",
            Some('c' | 'e' | 'k') => "0",
            Some('D') => "0th",
            Some('f') => "000000",
            Some('h' | 'I' | 'l') => "12",
            Some('j') => "000",
            Some('p') => "AM",
            Some('r') => "12:00:00 AM",
            Some('T') => "00:00:00",
            Some('U' | 'u' | 'V') => WEEK,
            Some('v') => "01",
            Some(c) => {
                out.push(c);
                continue;
            }
        });
    }
    Some(out)
}

/// The number EXTRACT gives for `field` of a zero value.
pub(super) fn extracted(field: &spg_sql::ast::ExtractField) -> Value<'static> {
    let week = *field == spg_sql::ast::ExtractField::Week;
    Value::numeric(if week { 613_566_757 } else { 0 }, 0)
}
