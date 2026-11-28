//! Calls the evaluation answers ahead of its dispatch table.

/// A name the evaluation answers before its dispatch table, which the
/// table's known names therefore miss: XML's syntax calls and the populate-record family.
pub(crate) fn answered_before_dispatch(name: &str) -> bool {
    super::xml_syntax_call(name)
        || matches!(
            name,
            "json_populate_record"
                | "jsonb_populate_record"
                | "__json_exists"
                | "__json_value"
                | "__json_query"
        )
}
