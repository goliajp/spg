//! The relations the server itself provides, as `pg_class` and
//! `pg_attribute` list them: the catalogs, in `pg_catalog`, and
//! `information_schema`'s, in their own namespace.

use alloc::collections::BTreeMap;
use alloc::vec::Vec;

use spg_sql::catalog_registry::{INFORMATION_SCHEMA_OID, INFORMATION_SCHEMA_RELATIONS};
use spg_storage::{Catalog, ColumnSchema};

use super::{CATALOG_RELATIONS, catalog_relation_columns_built};

static SHAPES: spin::Once<BTreeMap<&'static str, Vec<ColumnSchema>>> = spin::Once::new();

/// The columns of the catalog relation `name`, worked out once: a catalog's
/// shape does not follow what the database holds, and reading it off the
/// catalog synthesized every row only to drop them (pg_attribute and
/// pg_class did that for every catalog on every query).
/// Worked out on an empty catalog: on the caller's, pg_views renders each view, and a view
/// over a catalog asks for this shape again while it is being built.
pub(crate) fn shape(name: &str) -> Option<&'static [ColumnSchema]> {
    let shapes = SHAPES.call_once(|| {
        let empty = Catalog::default();
        (CATALOG_RELATIONS.iter())
            .filter_map(|(n, ..)| Some((*n, catalog_relation_columns_built(n, &empty)?)))
            .collect()
    });
    shapes.get(name).map(Vec::as_slice)
}

pub(super) struct BuiltinRelation {
    pub(super) name: &'static str,
    pub(super) oid: i64,
    pub(super) relkind: &'static str,
    pub(super) namespace: i64,
    pub(super) columns: Option<alloc::borrow::Cow<'static, [ColumnSchema]>>,
}

pub(super) fn all(cat: &Catalog) -> impl Iterator<Item = BuiltinRelation> + '_ {
    all_where(cat, |_| true)
}

/// The catalogs every database shares, in the `pg_global` tablespace.
pub(super) const SHARED_CATALOGS: [i64; 11] = [
    1213, 1214, 1260, 1261, 1262, 2396, 2964, 3592, 6000, 6100, 6243,
];

/// The system views PostgreSQL makes `security_barrier`.
pub(super) const SECURITY_BARRIER_VIEWS: [i64; 3] = [12053, 12058, 12063];

/// `pg_tables`' rows for the system tables, all `owner`'s: a catalog has
/// indexes, information_schema's tables none.
pub(super) fn pg_tables_rows(owner: &str) -> Vec<spg_storage::Row<'static>> {
    use spg_storage::Value;
    let catalogs = (CATALOG_RELATIONS.iter())
        .filter(|r| r.2 == "r")
        .map(|r| (r.0, r.1, "pg_catalog"));
    let info = (INFORMATION_SCHEMA_RELATIONS.iter())
        .filter(|r| r.2 == "r")
        .map(|r| (r.0, r.1, "information_schema"));
    (catalogs.chain(info))
        .map(|(name, oid, schema)| {
            let tablespace = if SHARED_CATALOGS.contains(&oid) {
                Value::text("pg_global")
            } else {
                Value::Null
            };
            spg_storage::Row::new(alloc::vec![
                Value::text(schema),
                Value::text(name),
                Value::text(alloc::string::String::from(owner)),
                tablespace,
                Value::Bool(schema == "pg_catalog"),
                Value::Bool(false),
                Value::Bool(false),
                Value::Bool(false),
            ])
        })
        .collect()
}

/// The name and namespace of the built-in relation `oid`, its columns not worked out.
pub(super) fn named(oid: i64) -> Option<(&'static str, i64)> {
    let catalog = CATALOG_RELATIONS
        .iter()
        .find(|r| r.1 == oid)
        .map(|r| (r.0, 11));
    catalog.or_else(|| {
        (INFORMATION_SCHEMA_RELATIONS.iter())
            .find(|r| r.1 == oid)
            .map(|r| (r.0, INFORMATION_SCHEMA_OID))
    })
}

/// Those of [`all`] whose oid `keep` takes, their columns worked out only for them.
pub(super) fn all_where<'c>(
    cat: &'c Catalog,
    keep: impl Fn(i64) -> bool + Copy + 'c,
) -> impl Iterator<Item = BuiltinRelation> + 'c {
    let catalogs =
        CATALOG_RELATIONS
            .iter()
            .filter(move |r| keep(r.1))
            .map(|(name, oid, relkind, _)| BuiltinRelation {
                name,
                oid: *oid,
                relkind,
                namespace: 11,
                columns: shape(name).map(alloc::borrow::Cow::Borrowed),
            });
    let info = INFORMATION_SCHEMA_RELATIONS
        .iter()
        .filter(move |r| keep(r.1))
        .map(|(name, oid, relkind)| BuiltinRelation {
            name,
            oid: *oid,
            relkind,
            namespace: INFORMATION_SCHEMA_OID,
            columns: super::information_schema_columns(name).map(alloc::borrow::Cow::Owned),
        });
    catalogs.chain(info)
}

/// The row type of the system catalog `name` (as written, or as it is materialised): its oid
/// and name.
pub(crate) fn catalog_row_type(name: &str) -> Option<(i64, alloc::string::String)> {
    // an information_schema view, named as it is off the search path
    if let Some(view) = name.strip_prefix("__spg_info_") {
        let (.., relid, _) = INFORMATION_SCHEMA_RELATIONS
            .iter()
            .find(|(n, ..)| *n == view)?;
        let oid = super::info_schema_types::row_type_of(*relid)?;
        return Some((oid, alloc::format!("information_schema.{view}")));
    }
    let bare = name.strip_prefix("__spg_").unwrap_or(name);
    let (_, relid, ..) = CATALOG_RELATIONS.iter().find(|(n, ..)| *n == bare)?;
    let oid = super::builtin_types::row_type_of(*relid)?;
    Some((oid, super::builtin_types::name(oid)?))
}

#[cfg(test)]
mod tests {
    use super::{CATALOG_RELATIONS, catalog_relation_columns_built};

    /// The cache in `shape` is sound only while no catalog's columns depend
    /// on what the database holds.
    #[test]
    fn a_catalog_shape_does_not_follow_what_the_database_holds() {
        let mut e = crate::Engine::new();
        for sql in [
            "CREATE TABLE t (a int PRIMARY KEY, b text)",
            "CREATE VIEW v AS SELECT a FROM t",
            "CREATE TYPE c AS (x int)",
            "CREATE TYPE m AS ENUM ('a')",
            "CREATE DOMAIN d AS int",
            "CREATE FUNCTION f() RETURNS int LANGUAGE sql AS 'select 1'",
            "CREATE INDEX i ON t (b)",
            "CREATE SEQUENCE s",
            "CREATE SCHEMA sc",
            "CREATE ROLE r",
            "CREATE EXTENSION hstore",
            "CREATE STATISTICS st ON a, b FROM t",
            "CREATE PUBLICATION p FOR TABLE t",
        ] {
            e.execute(sql).unwrap();
        }
        let empty = spg_storage::Catalog::default();
        let held = e.active_catalog();
        let shaped = (CATALOG_RELATIONS.iter())
            .filter(|(name, ..)| catalog_relation_columns_built(name, &empty).is_some())
            .count();
        assert!(shaped > 100, "{shaped} catalogs have a shape");
        for (name, ..) in CATALOG_RELATIONS {
            assert_eq!(
                catalog_relation_columns_built(name, held),
                catalog_relation_columns_built(name, &empty),
                "{name}"
            );
        }
    }
}
