//! The operators hstore 1.8 and pgvector 0.8.2 bring, by symbol, as their
//! `pg_operator` rows name them.

/// Whether the extension that brings the type `ty` has an operator `sym`,
/// as hstore 1.8 and pgvector 0.8.2 list theirs in `pg_operator`.
pub(crate) fn has_operator(ty: &str, sym: &str) -> bool {
    let ops: &[&str] = match super::extension_types::extension_of(ty) {
        Some("hstore") => &[
            "#<#", "#<=#", "#=", "#>#", "#>=#", "%#", "%%", "-", "->", "<>", "<@", "=", "?", "?&",
            "?|", "@>", "||",
        ],
        Some("vector") => &[
            "*", "+", "-", "<", "<#>", "<%>", "<+>", "<->", "<=", "<=>", "<>", "<~>", "=", ">",
            ">=", "||",
        ],
        _ => &[],
    };
    ops.contains(&sym)
}
