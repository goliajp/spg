//! `pg_config()`: what PostgreSQL reports about how it was built and
//! installed. SPG was built by no C compiler and has no installation tree;
//! each name answers what the host says (the server reports where its
//! binary is), the version is SPG's own, and the rest is empty.

use alloc::string::String;
use alloc::vec::Vec;

use spg_storage::{ColumnSchema, DataType, Row, Value};

/// PostgreSQL 18's names, in its order.
const NAMES: &[&str] = &[
    "BINDIR",
    "DOCDIR",
    "HTMLDIR",
    "INCLUDEDIR",
    "PKGINCLUDEDIR",
    "INCLUDEDIR-SERVER",
    "LIBDIR",
    "PKGLIBDIR",
    "LOCALEDIR",
    "MANDIR",
    "SHAREDIR",
    "SYSCONFDIR",
    "PGXS",
    "CONFIGURE",
    "CC",
    "CPPFLAGS",
    "CFLAGS",
    "CFLAGS_SL",
    "LDFLAGS",
    "LDFLAGS_EX",
    "LDFLAGS_SL",
    "LIBS",
    "VERSION",
];

pub(crate) fn columns() -> Vec<ColumnSchema> {
    alloc::vec![
        ColumnSchema::new("name", DataType::Text, true),
        ColumnSchema::new("setting", DataType::Text, true),
    ]
}

pub(crate) fn rows() -> Vec<Row<'static>> {
    let host = crate::host::pg_config().unwrap_or_default();
    let setting = |name: &str| match host.iter().find(|(n, _)| n == name) {
        Some((_, v)) => v.clone(),
        None if name == "VERSION" => String::from(crate::PG_VERSION_STRING),
        None => String::new(),
    };
    NAMES
        .iter()
        .map(|n| {
            Row::new(alloc::vec![
                Value::text(String::from(*n)),
                Value::text(setting(n))
            ])
        })
        .collect()
}
