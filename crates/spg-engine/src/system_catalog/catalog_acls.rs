//! The privileges PostgreSQL 18.6 ships on its own catalog tables and views
//! (`pg_class.relacl`): the bootstrap superuser holds everything and PUBLIC
//! may read, except where a catalog holds secrets or server state.

use alloc::string::String;

/// Only the owner: passwords, statistics, server files.
const OWNER_ONLY: [&str; 12] = [
    "pg_authid",
    "pg_config",
    "pg_file_settings",
    "pg_hba_file_rules",
    "pg_ident_file_mappings",
    "pg_largeobject",
    "pg_replication_origin_status",
    "pg_shadow",
    "pg_statistic",
    "pg_statistic_ext_data",
    "pg_subscription",
    "pg_user_mapping",
];

/// Readable by `pg_read_all_stats` rather than PUBLIC.
const READ_ALL_STATS: [&str; 4] = [
    "pg_aios",
    "pg_backend_memory_contexts",
    "pg_shmem_allocations",
    "pg_shmem_allocations_numa",
];

/// `information_schema` relations PostgreSQL leaves without an ACL.
const INFORMATION_SCHEMA_BARE: [&str; 7] = [
    "_pg_foreign_data_wrappers",
    "_pg_foreign_servers",
    "_pg_foreign_table_columns",
    "_pg_foreign_tables",
    "_pg_user_mappings",
    "sql_parts",
    "transforms",
];

/// `relacl` of the catalog table or view `name` in namespace `ns`, owned by
/// `owner`; `None` where PostgreSQL has none.
pub(crate) fn relacl(ns: i64, name: &str, owner: &str) -> Option<String> {
    if ns == spg_sql::catalog_registry::INFORMATION_SCHEMA_OID {
        return (!INFORMATION_SCHEMA_BARE.contains(&name))
            .then(|| alloc::format!("{{{owner}=arwdDxtm/{owner},=r/{owner}}}"));
    }
    if ns != 11 {
        return None;
    }
    let extra = if OWNER_ONLY.contains(&name) {
        String::new()
    } else if READ_ALL_STATS.contains(&name) {
        alloc::format!(",pg_read_all_stats=r/{owner}")
    } else if name == "pg_settings" {
        alloc::format!(",=rw/{owner}")
    } else {
        alloc::format!(",=r/{owner}")
    };
    Some(alloc::format!("{{{owner}=arwdDxtm/{owner}{extra}}}"))
}

/// The `pg_init_privs` rows of the catalog's own relations: a `pg_catalog`
/// relation starts with the ACL it carries, which is what pg_dump diffs a
/// later grant against. `information_schema`'s are listed nowhere.
pub(crate) fn initial_relation_acls(
    cat: &spg_storage::Catalog,
    owner: &str,
) -> alloc::vec::Vec<(i64, String)> {
    super::builtin_relations::all(cat)
        .filter(|r| r.namespace == 11)
        .filter_map(|r| Some((r.oid, relacl(r.namespace, r.name, owner)?)))
        .collect()
}
