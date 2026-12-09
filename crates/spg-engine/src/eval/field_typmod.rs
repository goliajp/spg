//! The modifier a composite field declares (`atttypmod`), applied to a
//! value already coerced to the field's type: a time is rounded to its
//! precision, an interval or an `interval[]`'s elements to its fields and
//! precision, a `numeric(p, s)[]`'s elements to their scale; a
//! `varchar(n)[]`'s elements are cut where the cast is explicit and refused
//! when too long where it is not, as PostgreSQL 18.6 does for each.

use alloc::string::String;

use spg_sql::interval_typmod::IntervalTypmod;
use spg_storage::{DataType, IntervalKind, IntervalSpan, NumericCell, Value};

use super::EvalError;

fn failed(e: impl core::fmt::Display) -> EvalError {
    EvalError::TypeMismatch {
        detail: alloc::format!("{e}"),
    }
}

/// A text bound for a `varchar(n)` / `char(n)` field cut to `n` characters,
/// as an explicit cast cuts it.
pub(super) fn cut(v: Value<'static>, ty: DataType) -> Value<'static> {
    let n = match ty {
        DataType::Varchar(n) | DataType::Char(n) if n > 0 => n as usize,
        _ => return v,
    };
    match v {
        Value::Text(s) if s.chars().count() > n => {
            Value::text(s.chars().take(n).collect::<String>())
        }
        v => v,
    }
}

/// `v`, of the field's type `ty`, fitted to the field's `typmod`.
pub(super) fn apply(
    v: Value<'static>,
    ty: DataType,
    typmod: i32,
    name: &str,
    explicit: bool,
) -> Result<Value<'static>, EvalError> {
    if typmod < 0 {
        return Ok(v);
    }
    match ty {
        DataType::Timestamp
        | DataType::Timestamptz
        | DataType::Time
        | DataType::TimeTz
        | DataType::TimestampArray
        | DataType::TimestamptzArray
        | DataType::TimeArray
        | DataType::TimeTzArray => {
            let p = u8::try_from(typmod).unwrap_or(6);
            Ok(super::cast::round_temporal_to_precision(v, p))
        }
        DataType::Interval => {
            let t = IntervalTypmod::from_typmod(typmod).unwrap_or_default();
            Ok(super::cast::interval::adjust(v, t))
        }
        DataType::IntervalArray => {
            let t = IntervalTypmod::from_typmod(typmod).unwrap_or_default();
            Ok(interval_elements(v, t))
        }
        DataType::VarcharArray | DataType::CharArray => {
            let n = u32::try_from(typmod - 4).unwrap_or(0);
            if explicit {
                Ok(crate::char_arrays::cast(v, n, ty == DataType::CharArray))
            } else {
                crate::char_arrays::assign(ty, n, name, v).map_err(failed)
            }
        }
        DataType::NumericArray => numeric_elements(v, typmod, name),
        _ => Ok(v),
    }
}

/// Each finite element of an `interval[]` with `t` applied.
fn interval_elements(v: Value<'static>, t: IntervalTypmod) -> Value<'static> {
    let Value::IntervalArray(spans) = v else {
        return v;
    };
    let fitted = spans.into_iter().map(|span| {
        span.map(|s| match s.kind {
            IntervalKind::Finite => {
                let (months, days, micros) = t.adjust((s.months, s.days, s.micros));
                IntervalSpan {
                    months,
                    days,
                    micros,
                    kind: s.kind,
                }
            }
            _ => s,
        })
    });
    Value::IntervalArray(fitted.collect())
}

/// Each element of a `numeric[]` as a `numeric(p, s)` holds it.
fn numeric_elements(
    v: Value<'static>,
    typmod: i32,
    name: &str,
) -> Result<Value<'static>, EvalError> {
    let packed = typmod - 4;
    let elem = DataType::Numeric {
        precision: u16::try_from((packed >> 16) & 0xFFFF).unwrap_or(0),
        // the scale is signed in the low 11 bits
        scale: i16::try_from(((packed & 0x7FF) ^ 0x400) - 0x400).unwrap_or(0),
    };
    let Value::NumericArray(cells) = v else {
        return Ok(v);
    };
    let mut out = alloc::vec::Vec::with_capacity(cells.len());
    for cell in cells {
        out.push(match cell {
            None => None,
            Some(c) => {
                let fitted = crate::conversions::coerce_value(c.to_value(), elem, name, 0);
                NumericCell::from_value(&fitted.map_err(failed)?)
            }
        });
    }
    Ok(Value::NumericArray(out))
}
