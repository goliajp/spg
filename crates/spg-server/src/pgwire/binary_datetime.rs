//! A date, timestamp or timestamptz parameter in the binary format: days or microseconds from
//! 2000-01-01, the extremes being the infinities, as PostgreSQL 18.6's `date_recv` and
//! `timestamp_recv` read them.

use spg_storage::Value;

use super::bind_error::BindError;

/// 2000-01-01 counted from 1970-01-01, in days and in microseconds.
const EPOCH_DAYS: i32 = 10_957;
const EPOCH_MICROS: i64 = 946_684_800_000_000;

/// The first day and the day after the last one a date holds, counted from 2000-01-01
/// (4714-11-24 BC and 5874898-01-01).
const DATE_FIRST: i32 = -2_451_545;
const DATE_END: i32 = 2_145_031_949;

/// The first instant a timestamp holds from 1970, 4714-11-24 00:00 UTC BC.
const TS_FIRST: i64 = -210_866_803_200_000_000;

/// Why a value is refused: PG's own sentence, raised with SQLSTATE 22008.
fn out_of_range(what: &str) -> BindError {
    BindError::Value(spg_engine::EngineError::Eval(
        spg_engine::eval::EvalError::Raised {
            sqlstate: "22008".into(),
            message: format!("{what} out of range"),
        },
    ))
}

/// The value of a date (1082), timestamp (1114) or timestamptz (1184) parameter; `None` for any
/// other type. A finite value outside the type's range is refused, the timestamp's ending at the
/// last microsecond SPG holds, 294247-01-10 04:00:54.775806 UTC.
pub(super) fn decode(oid: u32, bytes: &[u8]) -> Option<Result<Value<'static>, BindError>> {
    let wrong_size = |name: &str, n: usize| {
        BindError::from(format!(
            "Bind binary {name} must be {n} bytes, got {}",
            bytes.len()
        ))
    };
    Some(match oid {
        1082 => match <[u8; 4]>::try_from(bytes) {
            Err(_) => Err(wrong_size("DATE", 4)),
            Ok(b) => match i32::from_be_bytes(b) {
                d @ (i32::MAX | i32::MIN) => Ok(Value::Date(d)),
                d if (DATE_FIRST..DATE_END).contains(&d) => Ok(Value::Date(d + EPOCH_DAYS)),
                _ => Err(out_of_range("date")),
            },
        },
        1114 | 1184 => match <[u8; 8]>::try_from(bytes) {
            Err(_) => Err(wrong_size("TIMESTAMP", 8)),
            Ok(b) => match i64::from_be_bytes(b) {
                t @ (i64::MAX | i64::MIN) => Ok(Value::Timestamp(t)),
                t => t
                    .checked_add(EPOCH_MICROS)
                    .filter(|t| (TS_FIRST..i64::MAX).contains(t))
                    .map(Value::Timestamp)
                    .ok_or_else(|| out_of_range("timestamp")),
            },
        },
        _ => return None,
    })
}

/// A date as `date_send` writes it, the infinities as the i32's extremes.
pub(super) fn days_out(d: i32) -> i32 {
    match d {
        i32::MAX | i32::MIN => d,
        _ => d - EPOCH_DAYS,
    }
}

/// A timestamp as `timestamp_send` writes it, the infinities as the i64's extremes.
pub(super) fn micros_out(t: i64) -> i64 {
    match t {
        i64::MAX | i64::MIN => t,
        _ => t - EPOCH_MICROS,
    }
}

/// The same value as an array element, whose refusal is a message.
pub(super) fn element(oid: u32, bytes: &[u8]) -> Result<Value<'static>, String> {
    match decode(oid, bytes) {
        Some(Ok(v)) => Ok(v),
        Some(Err(BindError::Protocol(msg))) => Err(msg),
        Some(Err(BindError::Value(e))) => Err(e.to_string()),
        None => Err(format!("Bind binary: OID {oid} is not a date or timestamp")),
    }
}
