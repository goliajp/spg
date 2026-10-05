//! What PostgreSQL says about a call that names no function it can find.

/// A function's name as the statement wrote it: a sequence call is drawn
/// under an internal one.
pub(crate) fn written_function_name(name: &str) -> &str {
    name.strip_prefix("__")
        .and_then(|n| n.strip_suffix("_draw"))
        .unwrap_or(name)
}

pub(crate) const NO_FUNCTION_HINT: &str = "\nHINT:  No function matches the given name and argument types. You might need to add explicit type casts.";
