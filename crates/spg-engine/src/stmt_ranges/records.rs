//! The bounds of a range over a composite type: kept as the record's text,
//! they order as the records do, field by field, not as their text sorts.

use alloc::string::String;
use alloc::vec::Vec;
use core::cmp::Ordering;

use spg_storage::{DataType, Value};

use super::with_declared;

/// The fields of a composite type, by name and type.
pub(super) type Fields = Vec<(String, DataType)>;

/// The fields of the composite type range type `d` is over.
pub(super) fn of(cat: &spg_storage::Catalog, d: &spg_storage::RangeTypeDef) -> Option<Fields> {
    if !crate::ddl::range_type::is_record(d) {
        return None;
    }
    let def = cat.composite_types().get(d.subtype_type.as_deref()?)?;
    Some(def.fields.clone())
}

/// The type numbered `n` when the range being compared is over a record.
fn comparing() -> Option<u16> {
    #[cfg(feature = "std")]
    return match super::COMPARING.with(core::cell::Cell::get) {
        super::Mode::Record(n) => Some(n),
        _ => None,
    };
    #[cfg(not(feature = "std"))]
    None
}

/// The record a bound's text is, its fields of their types; a field of a
/// record type stays its text.
fn record(s: &str) -> Option<Vec<(String, Value<'static>)>> {
    let fields = with_declared(comparing()?, |d| d.record.clone())??;
    let raw = crate::eval::parse_record_text(s)?;
    if raw.len() != fields.len() {
        return None;
    }
    let field = |((name, ty), text): ((String, DataType), Option<String>)| {
        let v = match text {
            None => Value::Null,
            Some(t) if ty == DataType::Jsonb => Value::text(t),
            Some(t) => crate::conversions::coerce_value(Value::text(t), ty, "", 0).ok()?,
        };
        Some((name, v))
    };
    fields.into_iter().zip(raw).map(field).collect()
}

/// The order of two bounds, when the range being compared is over a record.
pub(super) fn cmp(a: &str, b: &str) -> Option<Ordering> {
    let (x, y) = (record(a)?, record(b)?);
    Some(crate::record_compare::record_order(&x, &y))
}

/// A record against a bound's text, when the range being compared is over a record.
pub(super) fn element_cmp(a: &Value<'_>, b: &Value<'_>) -> Option<Ordering> {
    let order = crate::record_compare::record_order;
    match (a, b) {
        (Value::Composite(x), Value::Text(y)) => Some(order(x, &record(y)?)),
        (Value::Text(x), Value::Composite(y)) => Some(order(&record(x)?, y)),
        _ => None,
    }
}

/// The sort key of a bound of a range over a record.
pub(super) fn key(a: &str) -> Option<crate::orderby::OrderKey> {
    crate::record_compare::record_key(&record(a)?).ok()
}
