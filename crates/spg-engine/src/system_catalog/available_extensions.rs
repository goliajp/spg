//! The extensions this build offers, as `pg_available_extensions()` and
//! `pg_available_extension_versions()` list them; the two views of the same
//! names read these functions, as on PostgreSQL.

use alloc::vec::Vec;

use spg_storage::{ColumnSchema, DataType, Row, Value};

/// An extension's comment, from its control file; pg_dump writes it back.
pub(crate) const EXTENSION_COMMENTS: &[(&str, &str)] = &[
    (
        "btree_gist",
        "support for indexing common datatypes in GiST",
    ),
    ("citext", "data type for case-insensitive character strings"),
    ("hstore", "data type for storing sets of (key, value) pairs"),
    (
        "pg_stat_statements",
        "track planning and execution statistics of all SQL statements executed",
    ),
    (
        "pg_trgm",
        "text similarity measurement and index searching based on trigrams",
    ),
    ("pgcrypto", "cryptographic functions"),
    ("plpgsql", "PL/pgSQL procedural language"),
    (
        "uuid-ossp",
        "generate universally unique identifiers (UUIDs)",
    ),
    (
        "vector",
        "vector data type and ivfflat and hnsw access methods",
    ),
];

/// Each offered extension: the versions an install may name, the default
/// last; whether only a superuser may install it, whether it is trusted,
/// whether it is relocatable, and the schema it is fixed to. Measured on
/// PostgreSQL 18.6 (vector on pgvector's image).
type Offered = (
    &'static str,
    &'static [&'static str],
    bool,
    bool,
    bool,
    Option<&'static str>,
);
const OFFERED: &[Offered] = &[
    ("plpgsql", &["1.0"], true, true, false, Some("pg_catalog")),
    ("vector", &["0.8.0"], true, false, true, None),
    (
        "pg_trgm",
        &["1.3", "1.4", "1.5", "1.6"],
        true,
        true,
        true,
        None,
    ),
    ("pgcrypto", &["1.3", "1.4"], true, true, true, None),
    (
        "hstore",
        &["1.4", "1.5", "1.6", "1.7", "1.8"],
        true,
        true,
        true,
        None,
    ),
    ("uuid-ossp", &["1.1"], true, true, true, None),
    (
        "btree_gist",
        &["1.2", "1.3", "1.4", "1.5", "1.6", "1.7", "1.8"],
        true,
        true,
        true,
        None,
    ),
];

fn comment(name: &str) -> Value<'static> {
    EXTENSION_COMMENTS
        .iter()
        .find(|(n, _)| *n == name)
        .map_or(Value::Null, |(_, c)| Value::text(*c))
}

/// The columns of `name`, if it is one of the two functions.
pub(crate) fn columns(name: &str) -> Option<Vec<ColumnSchema>> {
    let col = |n: &str, ty| ColumnSchema::new(n, ty, true);
    Some(match name {
        "pg_available_extensions" => alloc::vec![
            col("name", DataType::Name),
            col("default_version", DataType::Text),
            col("comment", DataType::Text),
        ],
        "pg_available_extension_versions" => alloc::vec![
            col("name", DataType::Name),
            col("version", DataType::Text),
            col("superuser", DataType::Bool),
            col("trusted", DataType::Bool),
            col("relocatable", DataType::Bool),
            col("schema", DataType::Name),
            col(
                "requires",
                DataType::ElemArray(spg_storage::ArrayElem::Name)
            ),
            col("comment", DataType::Text),
        ],
        _ => return None,
    })
}

/// The rows of `name`, if it is one of the two functions.
pub(crate) fn rows(name: &str) -> Option<Vec<Row<'static>>> {
    Some(match name {
        "pg_available_extensions" => (OFFERED.iter())
            .map(|(n, versions, ..)| {
                let default = versions.last().copied().unwrap_or_default();
                Row::new(alloc::vec![
                    Value::text(*n),
                    Value::text(default),
                    comment(n)
                ])
            })
            .collect(),
        "pg_available_extension_versions" => (OFFERED.iter())
            .flat_map(|&(n, versions, superuser, trusted, relocatable, schema)| {
                versions.iter().map(move |v| {
                    Row::new(alloc::vec![
                        Value::text(n),
                        Value::text(*v),
                        Value::Bool(superuser),
                        Value::Bool(trusted),
                        Value::Bool(relocatable),
                        schema.map_or(Value::Null, Value::text),
                        Value::Null,
                        comment(n),
                    ])
                })
            })
            .collect(),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use alloc::vec::Vec;

    use super::OFFERED;

    #[test]
    fn the_default_versions_are_the_installed_ones() {
        let defaults: Vec<(&str, &str)> = (OFFERED.iter())
            .map(|(n, v, ..)| (*n, *v.last().expect("a version")))
            .collect();
        assert_eq!(defaults, crate::system_catalog::INSTALLED_EXTENSIONS);
    }
}
