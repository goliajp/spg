//! 42703: a column that does not exist, or a field a composite does not have.

use super::strip_error_class;

/// A missing column (the qualified form unquoted, `column ea.no_such does not exist`), or a field
/// a composite does not have.
pub(super) fn undefined_column(msg: &str) -> bool {
    let named = [
        "does not exist",
        " in record data type",
        " not found in data type",
    ]
    .iter()
    .any(|w| msg.contains(w));
    (msg.contains("column \"") && named)
        || (strip_error_class(msg).starts_with("column ") && msg.ends_with(" does not exist"))
}
