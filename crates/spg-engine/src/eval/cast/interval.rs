//! A cast to a qualified interval (`::interval hour to minute`,
//! `::interval(1)`): text is read under the qualifier, and any interval
//! keeps only its fields and rounds its seconds.

use spg_sql::interval_typmod::IntervalTypmod;
use spg_storage::{IntervalKind, Value};

use crate::eval::EvalError;

/// The modifier a cast's type name carries, when it names a qualified
/// interval.
pub(crate) fn typmod(name: &str) -> Option<IntervalTypmod> {
    IntervalTypmod::from_type_name(name).filter(|t| t.is_some())
}

pub(crate) fn cast(v: Value<'static>, t: IntervalTypmod) -> Result<Value<'static>, EvalError> {
    let v = match v {
        Value::Text(s) => {
            let read = if crate::replay_mode::older_release() {
                t.read_before_920(&s)
            } else {
                t.read(&s)
            };
            let (months, days, micros) = read.ok_or_else(|| EvalError::TypeMismatch {
                detail: spg_sql::interval_typmod::input_error(&s),
            })?;
            return Ok(Value::Interval {
                months,
                days,
                micros,
                kind: IntervalKind::Finite,
            });
        }
        v @ (Value::Null | Value::Interval { .. }) => v,
        other => crate::conversions::coerce_value(other, spg_storage::DataType::Interval, "", 0)
            .map_err(|e| EvalError::TypeMismatch {
                detail: alloc::format!("{e}"),
            })?,
    };
    Ok(adjust(v, t))
}

/// An interval value with `t` applied; anything else as it is.
pub(crate) fn adjust(v: Value<'static>, t: IntervalTypmod) -> Value<'static> {
    match v {
        Value::Interval {
            months,
            days,
            micros,
            kind: IntervalKind::Finite,
        } => {
            let (months, days, micros) = t.adjust((months, days, micros));
            Value::Interval {
                months,
                days,
                micros,
                kind: IntervalKind::Finite,
            }
        }
        other => other,
    }
}

/// An interval value given `fields` and `precision`.
pub(crate) fn adjust_to(
    v: Value<'static>,
    fields: Option<spg_sql::interval_typmod::IntervalFields>,
    precision: Option<u8>,
) -> Value<'static> {
    adjust(v, IntervalTypmod { fields, precision })
}

/// The modifier an interval column declares, if it declares one.
pub(crate) fn column_typmod(col: &spg_storage::ColumnSchema) -> Option<IntervalTypmod> {
    let t = IntervalTypmod {
        fields: col.interval_fields,
        precision: col.time_precision,
    };
    (col.ty == spg_storage::DataType::Interval && t.is_some()).then_some(t)
}

/// A value bound for `col` as its type: text for a qualified interval
/// column is read under the qualifier, as PostgreSQL's input function
/// reads it (`'5'` is five minutes in an `interval minute` column).
pub(crate) fn coerce_for_column(
    v: Value<'static>,
    col: &spg_storage::ColumnSchema,
    pos: usize,
) -> Result<Value<'static>, crate::EngineError> {
    if let (Value::Text(s), Some(t)) = (&v, column_typmod(col)) {
        return cast(Value::Text(s.clone()), t).map_err(crate::EngineError::Eval);
    }
    crate::conversions::coerce_value(v, col.ty, &col.name, pos)
}

/// `information_schema.columns.interval_type` of `col`: its fields, with a
/// precision after a last field of SECOND (`SECOND(3)`); NULL for a column
/// that names none.
pub(crate) fn information_schema_type(col: &spg_storage::ColumnSchema) -> Value<'static> {
    match column_typmod(col).and_then(|t| Some((t.fields?, t.precision))) {
        Some((f, Some(p))) => Value::text(alloc::format!("{}({p})", f.sql())),
        Some((f, None)) => Value::text(f.sql()),
        None => Value::Null,
    }
}
