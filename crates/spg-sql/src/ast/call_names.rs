//! What a function call reports as its column's name.

use alloc::string::{String, ToString};

/// The name a function call reports as its column: `count(*)`, held as
/// `count_star` so the star arity survives the AST, reports `count`, and a
/// call written with its schema reports the bare name. The projection and
/// Describe both ask here, so a column has one name.
#[must_use]
pub fn canonical_function_name(name: &str) -> String {
    match name {
        "count_star" => "count".to_string(),
        "__substring_similar" => "substring".to_string(),
        // calls with a syntax of their own, held under a name no user can write
        "__json_exists" | "__json_value" | "__json_query" | "__xmlparse" | "__xmlserialize"
        | "__xmlpi" | "__xmlroot" => name[2..].to_string(),
        other => crate::namespace::bare_of(other).to_ascii_lowercase(),
    }
}

/// Whether a call stands for `IS DOCUMENT` or `IS JSON`, which have no name
/// of their own.
pub(super) fn is_test(name: &str) -> bool {
    matches!(name, "__xml_is_document" | "pg_is_json")
}
