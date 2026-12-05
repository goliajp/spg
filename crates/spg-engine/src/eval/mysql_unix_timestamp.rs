use spg_sql::ast::{CastTarget, Expr, Literal};
use spg_storage::{ColumnSchema, DataType, Value};

use super::{EvalContext, EvalError, mysql_dates, value_to_text};

const SECOND: i64 = 1_000_000;
const LAST_SECOND: i64 = 32_536_771_199;
const MAX_FSP: u16 = 6;

pub(super) fn evaluate(
    args: &[Value<'_>],
    ctx: &EvalContext<'_>,
) -> Result<Value<'static>, EvalError> {
    let [value] = args else {
        return super::unix_timestamp_of(args);
    };
    let (micros, scale) = match value {
        Value::Null => return Ok(Value::Null),
        Value::Date(days) => (Some(i64::from(*days) * 86_400 * SECOND), 0),
        Value::Timestamp(micros) | Value::Timestamptz(micros) => {
            (Some(*micros), micros_scale(*micros))
        }
        Value::Text(s) | Value::BpChar(s) => read(s, text_scale(s), ctx)?,
        Value::SmallInt(0) | Value::Int(0) | Value::BigInt(0) => (None, 0),
        Value::SmallInt(_) | Value::Int(_) | Value::BigInt(_) => {
            read(&value_to_text(value), 0, ctx)?
        }
        Value::Numeric { scale, .. } => read(&value_to_text(value), (*scale).min(MAX_FSP), ctx)?,
        _ => return super::unix_timestamp_of(args),
    };
    let micros = micros
        .map(|wall| match value {
            Value::Timestamptz(_) => wall,
            _ => ctx.session_localize(wall).unwrap_or(wall),
        })
        .filter(|&us| (SECOND..=(LAST_SECOND + 1) * SECOND - 1).contains(&us))
        .unwrap_or(0);
    if scale == 0 {
        Ok(Value::BigInt(micros / SECOND))
    } else {
        Ok(Value::numeric(
            i128::from(micros / 10_i64.pow(u32::from(MAX_FSP - scale))),
            scale,
        ))
    }
}

fn read(s: &str, scale: u16, ctx: &EvalContext<'_>) -> Result<(Option<i64>, u16), EvalError> {
    let date = mysql_dates::whole(s);
    if !ctx.typing_only && date.as_ref().is_none_or(|(_, cut)| *cut) {
        crate::mysql_truncation::note_datetime(s);
        crate::mysql_truncation::check()?;
    }
    let micros = date.and_then(|(v, _)| match v {
        Value::Date(days) => Some(i64::from(days) * 86_400 * SECOND),
        Value::Timestamp(us) => Some(us),
        _ => None,
    });
    Ok((micros, scale))
}

fn micros_scale(micros: i64) -> u16 {
    let fraction = micros.rem_euclid(SECOND);
    (0..=MAX_FSP)
        .find(|&n| fraction % 10_i64.pow(u32::from(MAX_FSP - n)) == 0)
        .unwrap_or(MAX_FSP)
}

fn text_scale(s: &str) -> u16 {
    let s = s.trim();
    let starts_date = s.bytes().take_while(u8::is_ascii_digit).count() >= 4;
    if !starts_date && mysql_dates::whole(s).is_none() {
        return MAX_FSP;
    }
    let Some((date, fraction)) = s.rsplit_once('.') else {
        return 0;
    };
    if !date.contains(':') && !date.bytes().all(|b| b.is_ascii_digit()) {
        return 0;
    }
    fraction
        .bytes()
        .take(usize::from(MAX_FSP))
        .take_while(u8::is_ascii_digit)
        .count() as u16
}

pub(crate) fn result_scale(arg: &Expr, cols: &[ColumnSchema]) -> u16 {
    match arg {
        Expr::Literal(Literal::String(s)) => text_scale(s),
        Expr::Literal(Literal::Numeric { scale, .. }) => (*scale).min(MAX_FSP),
        Expr::Literal(Literal::Float(_)) => MAX_FSP,
        Expr::Literal(_) => 0,
        Expr::Column(name) => {
            crate::describe::columns::column(cols, name).map_or(MAX_FSP, |c| match c.ty {
                DataType::Timestamp | DataType::Timestamptz => u16::from(c.mysql_fsp.unwrap_or(0)),
                DataType::Date
                | DataType::SmallInt
                | DataType::Int
                | DataType::BigInt
                | DataType::Year => 0,
                DataType::Numeric { scale, .. } => u16::try_from(scale).unwrap_or(0).min(MAX_FSP),
                _ => MAX_FSP,
            })
        }
        Expr::Cast {
            target: CastTarget::Date,
            ..
        } => 0,
        Expr::Cast {
            target: CastTarget::Timestamp | CastTarget::Timestamptz,
            expr,
        } => {
            if let Expr::Literal(Literal::String(s)) = expr.as_ref() {
                text_scale(s)
            } else {
                0
            }
        }
        _ => MAX_FSP,
    }
}
