//! An array of anonymous records, as `ARRAY[ROW(1, 'x'), ROW(2, 'y')]`
//! builds it: PostgreSQL 18.6's `record[]`, whose elements keep their
//! fields and field types, so `(arr[1]).f1` is the integer it was. SPG built
//! a `text[]` of the records' text.

use alloc::string::String;
use alloc::vec::Vec;

use spg_storage::Value;

/// The array `ARRAY[…]` builds when it holds records: every element a
/// record or NULL, one at least a record.
pub(crate) fn of(items: &[Value<'static>]) -> Option<Value<'static>> {
    let records = items
        .iter()
        .all(|v| matches!(v, Value::Composite(_) | Value::Null))
        && items.iter().any(|v| matches!(v, Value::Composite(_)));
    records.then(|| Value::RecordArray(items.to_vec()))
}

/// Its text: each record's text as an array element, `{"(1,x)","(2,y)"}`.
pub(crate) fn text(items: &[Value<'static>]) -> String {
    let texts: Vec<Option<String>> = items
        .iter()
        .map(|v| (!v.is_null()).then(|| crate::eval::value_to_text(v)))
        .collect();
    crate::eval::format_text_array(&texts)
}
