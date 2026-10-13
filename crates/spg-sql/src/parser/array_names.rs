//! A built-in array type by the name the catalog gives it: `_int4` is
//! `int4[]`, as PostgreSQL 18.6 takes it in a column, a cast or a
//! function's signature.

/// The element of a built-in array type written by its catalog name.
pub(crate) fn internal_array_element(name: &str) -> Option<&'static str> {
    const ELEMENTS: [&str; 29] = [
        "int2",
        "int4",
        "int8",
        "float4",
        "float8",
        "numeric",
        "text",
        "varchar",
        "bpchar",
        "bool",
        "date",
        "time",
        "timetz",
        "timestamp",
        "timestamptz",
        "interval",
        "uuid",
        "json",
        "jsonb",
        "bytea",
        "oid",
        "inet",
        "cidr",
        "macaddr",
        "macaddr8",
        "bit",
        "varbit",
        "xml",
        "money",
    ];
    let e = name.strip_prefix('_')?;
    ELEMENTS.into_iter().find(|k| k.eq_ignore_ascii_case(e))
}
