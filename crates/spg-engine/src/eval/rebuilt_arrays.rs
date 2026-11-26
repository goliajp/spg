//! An array of the same kind as another, from element values.

use alloc::string::ToString;

use spg_storage::Value;

use super::values::integer_cell;

/// v7.39 (read01 round 72) — rebuild an array of the SAME variant as `model`
/// from element values: the mirror of `array_element_at`. A value that does
/// not fit the element type is the caller's error to phrase (`None` here).
pub(crate) fn array_rebuild(model: &Value<'_>, elems: &[Value<'static>]) -> Option<Value<'static>> {
    macro_rules! build {
        ($variant:ident, $conv:expr) => {{
            let mut out = alloc::vec::Vec::with_capacity(elems.len());
            for e in elems {
                if matches!(e, Value::Null) {
                    out.push(None);
                    continue;
                }
                out.push(Some(($conv)(e)?));
            }
            Some(Value::$variant(out))
        }};
    }
    let as_i64 = |v: &Value<'_>| -> Option<i64> {
        match v {
            Value::SmallInt(n) => Some(i64::from(*n)),
            Value::Int(n) => Some(i64::from(*n)),
            Value::BigInt(n) => Some(*n),
            _ => None,
        }
    };
    match model {
        Value::RegArray(e, _) => super::reg_arrays::rebuild(*e, elems),
        Value::TextArray(_) => build!(TextArray, |e: &Value<'_>| match e {
            Value::Text(s) => Some(s.as_ref().to_string()),
            _ => None,
        }),
        Value::VarcharArray(_) => build!(VarcharArray, |e: &Value<'_>| match e {
            Value::Text(s) => Some(s.as_ref().to_string()),
            _ => None,
        }),
        Value::CharArray(_) => build!(CharArray, |e: &Value<'_>| match e {
            Value::BpChar(s) => Some(s.as_ref().to_string()),
            _ => None,
        }),
        Value::JsonArray(_) => build!(JsonArray, |e: &Value<'_>| match e {
            Value::Json(s) | Value::Text(s) => Some(s.as_ref().to_string()),
            _ => None,
        }),
        Value::JsonbArray(_) => build!(JsonbArray, |e: &Value<'_>| match e {
            Value::Json(s) | Value::Text(s) => Some(s.as_ref().to_string()),
            _ => None,
        }),
        Value::IntArray(_) => build!(IntArray, |e: &Value<'_>| as_i64(e)
            .and_then(|n| i32::try_from(n).ok())),
        Value::BigIntArray(_) => build!(BigIntArray, as_i64),
        Value::SmallIntArray(_) => build!(SmallIntArray, |e: &Value<'_>| as_i64(e)
            .and_then(|n| i16::try_from(n).ok())),
        Value::BoolArray(_) => build!(BoolArray, |e: &Value<'_>| match e {
            Value::Bool(b) => Some(*b),
            _ => None,
        }),
        Value::FloatArray(_) => build!(FloatArray, |e: &Value<'_>| match e {
            Value::Float(f) => Some(*f),
            Value::Real(f) => Some(f64::from(*f)),
            other => as_i64(other).map(|n| n as f64),
        }),
        Value::NumericArray(_) => build!(NumericArray, |e: &Value<'_>| {
            spg_storage::NumericCell::from_value(e).or_else(|| as_i64(e).map(integer_cell))
        }),
        Value::RecordArray(_) => Some(Value::RecordArray(elems.to_vec())),
        Value::DateArray(_) => build!(DateArray, |e: &Value<'_>| match e {
            Value::Date(d) => Some(*d),
            _ => None,
        }),
        Value::TimestampArray(_) => build!(TimestampArray, |e: &Value<'_>| match e {
            Value::Timestamp(t) => Some(*t),
            _ => None,
        }),
        Value::TimestamptzArray(_) => build!(TimestamptzArray, |e: &Value<'_>| match e {
            Value::Timestamp(t) => Some(*t),
            _ => None,
        }),
        Value::MoneyArray(_) => build!(MoneyArray, |e: &Value<'_>| match e {
            Value::Money(m) => Some(*m),
            _ => None,
        }),
        Value::UuidArray(_) => build!(UuidArray, |e: &Value<'_>| match e {
            Value::Uuid(u) => Some(*u),
            _ => None,
        }),
        Value::BytesArray(_) => build!(BytesArray, |e: &Value<'_>| match e {
            Value::Bytes(b) => Some(b.as_ref().to_vec()),
            _ => None,
        }),
        Value::RealArray(_) => build!(RealArray, |e: &Value<'_>| match e {
            Value::Real(x) => Some(*x),
            _ => None,
        }),
        Value::TimeArray(_) => build!(TimeArray, |e: &Value<'_>| match e {
            Value::Time(us) => Some(*us),
            _ => None,
        }),
        Value::TimeTzArray(_) => build!(TimeTzArray, |e: &Value<'_>| match e {
            Value::TimeTz { us, offset_secs } => Some((*us, *offset_secs)),
            _ => None,
        }),
        Value::InetArray(_) => build!(InetArray, |e: &Value<'_>| match e {
            Value::Inet { family, bits, addr } => Some((*family, *bits, *addr)),
            _ => None,
        }),
        Value::XmlArray(_) => build!(XmlArray, |e: &Value<'_>| match e {
            Value::Xml(x) => Some(x.as_ref().into()),
            _ => None,
        }),
        Value::IntervalArray(_) => build!(IntervalArray, |e: &Value<'_>| match e {
            Value::Interval {
                months,
                days,
                micros,
                kind,
            } => Some(spg_storage::IntervalSpan {
                months: *months,
                days: *days,
                micros: *micros,
                kind: *kind,
            }),
            _ => None,
        }),
        _ => None,
    }
}
