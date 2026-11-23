//! What each view is read from: the columns a query over SPG's own
//! catalogs answers, and the query.

pub(super) const SYSTEM: &str = "n.nspname IN ('pg_catalog', 'information_schema', 'pg_toast')";
pub(super) const RELATIONS: &str = "FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace";
const NONE: &str = "SELECT 1 AS x WHERE false";

/// `(view, the columns the source answers, the source)`. `{user}` and
/// `{sys}` stand for the relations outside and inside the system schemas.
pub(super) const SOURCES: &[(&str, &str, &str)] = &[
    ("pg_aios", "", NONE),
    ("pg_backend_memory_contexts", "", NONE),
    (
        "pg_cursors",
        "name,statement,is_holdable,is_binary,is_scrollable,creation_time",
        "SELECT name, statement, is_holdable, is_binary, is_scrollable, creation_time FROM pg_cursor()",
    ),
    ("pg_stat_progress_basebackup", "", NONE),
    ("pg_stat_progress_cluster", "", NONE),
    ("pg_stat_progress_copy", "", NONE),
    ("pg_stat_wal_receiver", "", NONE),
    ("pg_stat_xact_user_functions", "", NONE),
    (
        "pg_stat_recovery_prefetch",
        "wal_distance,block_distance,io_depth",
        "SELECT 0 AS wal_distance, 0 AS block_distance, 0 AS io_depth",
    ),
    (
        "pg_config",
        "name,setting",
        "SELECT name, setting FROM pg_config()",
    ),
    (
        "pg_available_extensions",
        "name,default_version,installed_version,comment",
        "SELECT e.name, e.default_version, x.extversion AS installed_version, e.comment \
         FROM pg_available_extensions() e LEFT JOIN pg_extension x ON x.extname = e.name",
    ),
    (
        "pg_available_extension_versions",
        "name,version,installed,superuser,trusted,relocatable,schema,requires,comment",
        "SELECT e.name, e.version, x.extname IS NOT NULL AS installed, e.superuser, e.trusted, \
         e.relocatable, e.schema, e.requires, e.comment FROM pg_available_extension_versions() e \
         LEFT JOIN pg_extension x ON x.extname = e.name AND x.extversion = e.version",
    ),
    ("pg_wait_events", "type,name,description", "{wait_events}"),
    (
        "pg_stat_database_conflicts",
        "datid,datname",
        "SELECT oid AS datid, datname FROM pg_database",
    ),
    ("pg_stat_gssapi", "pid", "SELECT pid FROM pg_stat_activity"),
    ("pg_stat_ssl", "pid", "SELECT pid FROM pg_stat_activity"),
    (
        "pg_stat_replication_slots",
        "slot_name",
        "SELECT slot_name FROM pg_replication_slots",
    ),
    (
        "pg_stat_subscription",
        "subid,subname,pid,leader_pid",
        "SELECT oid AS subid, subname, NULL::integer AS pid, NULL::integer AS leader_pid \
         FROM pg_subscription",
    ),
    (
        "pg_stat_all_tables",
        "*",
        "SELECT * FROM pg_stat_user_tables UNION ALL SELECT * FROM pg_stat_sys_tables",
    ),
    (
        "pg_stat_sys_tables",
        "relid,schemaname,relname",
        "{sys_tables}",
    ),
    (
        "pg_stat_all_indexes",
        "*",
        "SELECT * FROM pg_stat_user_indexes UNION ALL SELECT * FROM pg_stat_sys_indexes",
    ),
    (
        "pg_stat_sys_indexes",
        "relid,indexrelid,schemaname,relname,indexrelname",
        "{sys_indexes}",
    ),
    (
        "pg_stat_xact_user_tables",
        "relid,schemaname,relname",
        "SELECT relid, schemaname, relname FROM pg_stat_user_tables",
    ),
    (
        "pg_stat_xact_sys_tables",
        "relid,schemaname,relname",
        "{sys_tables}",
    ),
    (
        "pg_stat_xact_all_tables",
        "*",
        "SELECT * FROM pg_stat_xact_user_tables UNION ALL SELECT * FROM pg_stat_xact_sys_tables",
    ),
    (
        "pg_statio_user_indexes",
        "relid,indexrelid,schemaname,relname,indexrelname",
        "SELECT relid, indexrelid, schemaname, relname, indexrelname FROM pg_stat_user_indexes",
    ),
    (
        "pg_statio_sys_indexes",
        "relid,indexrelid,schemaname,relname,indexrelname",
        "{sys_indexes}",
    ),
    (
        "pg_statio_all_indexes",
        "*",
        "SELECT * FROM pg_statio_user_indexes UNION ALL SELECT * FROM pg_statio_sys_indexes",
    ),
    (
        "pg_statio_sys_tables",
        "relid,schemaname,relname",
        "{sys_tables}",
    ),
    (
        "pg_statio_all_tables",
        "*",
        "SELECT * FROM pg_statio_user_tables UNION ALL SELECT * FROM pg_statio_sys_tables",
    ),
    (
        "pg_statio_user_sequences",
        "relid,schemaname,relname",
        "{user_sequences}",
    ),
    (
        "pg_statio_sys_sequences",
        "relid,schemaname,relname",
        "{sys_sequences}",
    ),
    (
        "pg_statio_all_sequences",
        "*",
        "SELECT * FROM pg_statio_user_sequences UNION ALL SELECT * FROM pg_statio_sys_sequences",
    ),
];
