//! 42703: a column that does not exist, or a field a composite does not have; 42804: a field of a
//! column of no composite type.

use super::strip_error_class;

/// The code of a message about a column or a field it names, if it is one.
pub(super) fn column_code(msg: &str) -> Option<&'static str> {
    if msg.contains("cannot assign to field") && msg.contains("is not a composite type") {
        return Some("42804");
    }
    undefined_column(msg).then_some("42703")
}

/// A missing column (the qualified form unquoted, `column ea.no_such does not exist`), or a field
/// a composite does not have.
fn undefined_column(msg: &str) -> bool {
    let named = [
        "does not exist",
        " in record data type",
        " not found in data type",
        " no such column in data type",
    ]
    .iter()
    .any(|w| msg.contains(w));
    (msg.contains("column \"") && named)
        || (strip_error_class(msg).starts_with("column ") && msg.ends_with(" does not exist"))
}
