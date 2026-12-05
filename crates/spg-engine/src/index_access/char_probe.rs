//! Probes of an index whose entries come from a `char(n)` column.
//!
//! A `char(n)` value is stored blank-padded, and both of its key spaces
//! key it by the text with its trailing blanks trimmed: the byte space
//! through `IndexKey::from_value`, the locale space through the ICU sort
//! key of the trimmed text. A probe has to be put into the same shape,
//! or `c = 'ab'` looks for `ab` among entries keyed `ab   ` and an index
//! turns a matching row into no row.

use alloc::borrow::Cow;

use spg_storage::{ColumnSchema, DataType, Value};

/// The value a probe keys by. A `bpchar` value always drops its trailing
/// blanks (compared with text, it is cast to text, which drops them too);
/// a text value probing a `char(n)` column drops them because the
/// entries did.
pub(crate) fn trimmed<'v>(col: &ColumnSchema, value: &'v Value<'v>) -> Cow<'v, Value<'v>> {
    match value {
        Value::BpChar(t) => Cow::Owned(Value::Text(Cow::Borrowed(t.trim_end_matches(' ')))),
        Value::Text(t) if matches!(col.ty, DataType::Char(_)) && t.ends_with(' ') => {
            Cow::Owned(Value::Text(Cow::Borrowed(t.trim_end_matches(' '))))
        }
        _ => Cow::Borrowed(value),
    }
}

/// Whether a seek on `col` must decline this value and leave the
/// predicate to the scan. A text value ending in a blank means different
/// rows under the two comparisons a `char(n)` column takes part in: under
/// `bpchar` equality the blanks do not count, under text equality they
/// do and no stored value can match. The probe cannot tell which one the
/// statement asked for; the scan evaluates the predicate itself.
pub(crate) fn ambiguous(col: &ColumnSchema, value: &Value<'_>) -> bool {
    matches!(col.ty, DataType::Char(_)) && matches!(value, Value::Text(t) if t.ends_with(' '))
}

/// [`super::probe_in_space`] for a seek that answers a predicate: `None`
/// for a value [`ambiguous`] declines as well as for one the space cannot
/// hold, so the caller takes the scan either way.
pub(crate) fn seek_in_space(
    space: &super::ProbeSpace<'_>,
    col: &ColumnSchema,
    value: &Value<'_>,
) -> Option<spg_storage::IndexKey> {
    if ambiguous(col, value) {
        return None;
    }
    super::probe_in_space(space, col, value)
}
