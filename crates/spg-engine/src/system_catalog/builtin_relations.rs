//! The relations the server itself provides, as `pg_class` and
//! `pg_attribute` list them: the catalogs, in `pg_catalog`, and
//! `information_schema`'s, in their own namespace.

use alloc::vec::Vec;

use spg_sql::catalog_registry::{INFORMATION_SCHEMA_OID, INFORMATION_SCHEMA_RELATIONS};
use spg_storage::{Catalog, ColumnSchema};

use super::{CATALOG_RELATIONS, catalog_relation_columns};

pub(super) struct BuiltinRelation {
    pub(super) name: &'static str,
    pub(super) oid: i64,
    pub(super) relkind: &'static str,
    pub(super) namespace: i64,
    pub(super) columns: Option<Vec<ColumnSchema>>,
}

pub(super) fn all(cat: &Catalog) -> impl Iterator<Item = BuiltinRelation> + '_ {
    let catalogs = CATALOG_RELATIONS
        .iter()
        .map(|(name, oid, relkind, _)| BuiltinRelation {
            name,
            oid: *oid,
            relkind,
            namespace: 11,
            columns: catalog_relation_columns(name, cat),
        });
    let info = INFORMATION_SCHEMA_RELATIONS
        .iter()
        .map(|(name, oid, relkind)| BuiltinRelation {
            name,
            oid: *oid,
            relkind,
            namespace: INFORMATION_SCHEMA_OID,
            columns: crate::info_schema::info_schema_columns(name),
        });
    catalogs.chain(info)
}
