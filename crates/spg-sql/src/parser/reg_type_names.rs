//! The object-identifier alias type names a column may be declared with.

/// The canonical spelling of one, for `ColumnTypeName::Reg`; the parser
/// passes only the names listed here.
#[must_use]
pub(super) fn reg_type_name(name: &str) -> &'static str {
    const NAMES: [&str; 11] = [
        "regclass",
        "regtype",
        "regproc",
        "regprocedure",
        "regoper",
        "regoperator",
        "regnamespace",
        "regrole",
        "regconfig",
        "regdictionary",
        "regcollation",
    ];
    NAMES
        .into_iter()
        .find(|n| n.eq_ignore_ascii_case(name))
        .unwrap_or("regclass")
}
