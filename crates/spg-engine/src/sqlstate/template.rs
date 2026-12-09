//! The refusals of a to_date / to_timestamp template field.

/// A field the input is too short for, or whose text is not a number: 22007. Matched from the
/// start of the message, so an input-syntax error quoting the same words keeps its own code.
pub(super) fn field_error(msg: &str) -> bool {
    let msg = super::strip_error_class(msg);
    msg.starts_with("source string too short for \"")
        || (msg.starts_with("invalid value \"")
            && (msg.contains("\" DETAIL: Value must be an integer.")
                || msg.contains(" characters, but only ")))
}
