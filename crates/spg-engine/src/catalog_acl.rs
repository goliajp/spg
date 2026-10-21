//! Who may read the system catalogs. PostgreSQL grants SELECT on them to
//! PUBLIC and takes it back on the few that hold secrets or server files.

use alloc::format;

use crate::acl::ColRead;
use crate::{Engine, EngineError};

/// The catalog tables PUBLIC may not read.
const NOT_PUBLIC_TABLES: &[&str] = &[
    "pg_authid",
    "pg_largeobject",
    "pg_statistic",
    "pg_statistic_ext_data",
    "pg_user_mapping",
];

/// The catalog views PUBLIC may not read.
const NOT_PUBLIC_VIEWS: &[&str] = &[
    "pg_aios",
    "pg_backend_memory_contexts",
    "pg_config",
    "pg_file_settings",
    "pg_hba_file_rules",
    "pg_ident_file_mappings",
    "pg_replication_origin_status",
    "pg_shadow",
    "pg_shmem_allocations",
    "pg_shmem_allocations_numa",
];

/// The information_schema views PUBLIC may not read; `sql_parts` is the
/// one table among them.
const NOT_PUBLIC_INFO: &[&str] = &[
    "_pg_foreign_data_wrappers",
    "_pg_foreign_servers",
    "_pg_foreign_table_columns",
    "_pg_foreign_tables",
    "_pg_user_mappings",
    "sql_parts",
    "transforms",
];

/// Whether PUBLIC may read the system relation `name`, of
/// `information_schema` when `info`.
pub(crate) fn public_reads(name: &str, info: bool) -> bool {
    if info {
        !NOT_PUBLIC_INFO.contains(&name)
    } else {
        !NOT_PUBLIC_TABLES.contains(&name) && !NOT_PUBLIC_VIEWS.contains(&name)
    }
}

impl Engine {
    /// The answer for a read of `table` when it is a system catalog
    /// materialised for this statement; `None` for anything else.
    pub(crate) fn catalog_read(
        &self,
        table: &str,
        read: &ColRead,
    ) -> Option<Result<(), EngineError>> {
        let denied = |kind: &str, name: &str| {
            Some(Err(EngineError::Unsupported(format!(
                "permission denied for {kind} {name}"
            ))))
        };
        if let Some(name) = table.strip_prefix("__spg_info_") {
            return if NOT_PUBLIC_INFO.contains(&name) {
                denied(if name == "sql_parts" { "table" } else { "view" }, name)
            } else {
                Some(Ok(()))
            };
        }
        let pg = table
            .strip_prefix("__spg_")
            .filter(|n| n.starts_with("pg_"));
        let name = match pg {
            Some(n) => n,
            None if table.starts_with("__spg_mysql_") => return Some(Ok(())),
            // a view answered under its own name is checked by that name
            None if crate::select::meta_view_named(table).is_some() => table,
            None => return None,
        };
        if NOT_PUBLIC_TABLES.contains(&name) {
            return denied("table", name);
        }
        if NOT_PUBLIC_VIEWS.contains(&name) {
            return denied("view", name);
        }
        // granted column by column, all but the connection string
        if name == "pg_subscription" && (read.all || read.cols.contains("subconninfo")) {
            return denied("table", name);
        }
        Some(Ok(()))
    }
}
