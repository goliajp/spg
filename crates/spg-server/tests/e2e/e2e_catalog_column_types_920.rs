//! 9.2.0 — pg_catalog's columns carry PostgreSQL 18.6's types. Many were
//! declared as the type their values happened to be stored in: an `oid`
//! as bigint, a `name` as text, a `pg_lsn`, `xid` or `inet` as text or
//! bigint. Once a qualified column took its own relation's type, a
//! comparison such as `x.restart_lsn = '0/0'::pg_lsn` was refused with
//! "operator does not exist", and every client reading the result
//! description saw the wrong type.

use crate::common;
use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn catalog_columns_declare_postgres_types() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = common::ChildGuard(child);
    let cases = [
        ("pg_event_trigger", "evtowner", "oid"),
        ("pg_event_trigger", "evtenabled", "\"char\""),
        ("pg_foreign_server", "srvname", "name"),
        ("pg_seclabels", "objoid", "oid"),
        ("pg_shdepend", "deptype", "\"char\""),
        ("pg_stats_ext_exprs", "most_common_freqs", "real[]"),
        ("pg_statistic_ext_data", "stxdinherit", "boolean"),
        ("pg_auth_members", "member", "oid"),
        ("pg_database", "datname", "name"),
        ("pg_database", "datminmxid", "xid"),
        ("pg_description", "objoid", "oid"),
        ("pg_shdescription", "classoid", "oid"),
        ("pg_group", "grolist", "oid[]"),
        ("pg_language", "lanplcallfoid", "oid"),
        ("pg_partitioned_table", "partattrs", "int2vector"),
        ("pg_partitioned_table", "partcollation", "oidvector"),
        ("pg_range", "rngsubdiff", "regproc"),
        ("pg_replication_origin", "roident", "oid"),
        ("pg_replication_slots", "restart_lsn", "pg_lsn"),
        ("pg_rewrite", "ev_action", "pg_node_tree"),
        ("pg_sequence", "seqtypid", "oid"),
        ("pg_stat_activity", "client_addr", "inet"),
        ("pg_stat_activity", "backend_xmin", "xid"),
        (
            "pg_stat_progress_create_index",
            "current_locker_pid",
            "bigint",
        ),
        ("pg_stat_replication", "flush_lsn", "pg_lsn"),
        ("pg_stat_wal", "wal_bytes", "numeric"),
        ("pg_subscription", "subpublications", "text[]"),
        ("pg_subscription", "substream", "\"char\""),
        ("pg_publication", "pubowner", "oid"),
    ];
    for (rel, att, ty) in cases {
        let sql = format!(
            "SELECT format_type(a.atttypid, a.atttypmod) FROM pg_attribute a \
             WHERE a.attrelid = 'pg_catalog.{rel}'::regclass AND a.attname = '{att}'"
        );
        assert_eq!(ok(&mut s, &sql), [ty], "{rel}.{att}");
    }
}

#[test]
fn a_qualified_catalog_column_compares_as_its_type() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = common::ChildGuard(child);
    for (sql, want) in [
        (
            "SELECT count(*) FROM pg_replication_slots x \
             WHERE x.restart_lsn = '0/0'::pg_lsn OR x.catalog_xmin = '1'::xid",
            "0",
        ),
        (
            "SELECT count(*) FROM pg_stat_replication x, pg_class c \
             WHERE x.client_addr = '1.1.1.1'::inet AND x.sent_lsn = '0/0'::pg_lsn",
            "0",
        ),
        (
            "SELECT count(*) FROM pg_prepared_xacts x WHERE x.transaction = '1'::xid",
            "0",
        ),
        (
            "SELECT count(*) FROM pg_subscription x \
             WHERE x.subskiplsn = '0/0'::pg_lsn OR 'p' = ANY(x.subpublications)",
            "0",
        ),
        (
            "SELECT count(*) > 0 FROM pg_database x WHERE x.datminmxid = '1'::xid",
            "t",
        ),
        (
            "SELECT x.client_addr IS NULL OR x.client_addr << '0.0.0.0/0'::inet \
             OR x.client_addr << '::/0'::inet, pg_typeof(x.backend_xid) \
             FROM pg_stat_activity x WHERE x.pid = pg_backend_pid()",
            "t|xid",
        ),
    ] {
        assert_eq!(ok(&mut s, sql), [want], "{sql}");
    }
}

#[test]
fn catalog_rows_hold_values_of_their_types() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = common::ChildGuard(child);
    for sql in [
        "CREATE TABLE pt(a int, b text) PARTITION BY RANGE (a)",
        "CREATE TABLE t(a int)",
        "CREATE VIEW v AS SELECT a FROM t",
        "CREATE ROLE g1",
        "CREATE ROLE u1 LOGIN",
        "GRANT g1 TO u1",
    ] {
        ok(&mut s, sql);
    }
    for (sql, want) in [
        (
            "SELECT x.partstrat = 'r'::\"char\", partattrs, \
             pg_typeof(partattrs), pg_typeof(partcollation) \
             FROM pg_partitioned_table x WHERE x.partrelid = 'pt'::regclass",
            "t|1|int2vector|oidvector",
        ),
        (
            "SELECT x.ev_type = '1'::\"char\", ev_enabled, pg_typeof(ev_enabled) \
             FROM pg_rewrite x WHERE x.ev_class = 'v'::regclass",
            "t|O|\"char\"",
        ),
        (
            "SELECT x.grolist @> ARRAY[(SELECT oid FROM pg_roles WHERE rolname = 'u1')], \
             pg_typeof(grolist) FROM pg_group x WHERE x.groname = 'g1'",
            "t|oid[]",
        ),
        (
            "SELECT rngmultitypid, rngsubopc, rngcanonical, rngsubdiff FROM pg_range \
             WHERE rngtypid = 'int4range'::regtype",
            "4451|1978|int4range_canonical|int4range_subdiff",
        ),
        (
            "SELECT rngcanonical, rngsubdiff FROM pg_range WHERE rngtypid = 'tsrange'::regtype",
            "-|tsrange_subdiff",
        ),
        (
            "SELECT x.privtype = 'i'::\"char\", pg_typeof(privtype) FROM pg_init_privs x \
             WHERE x.objoid = 2200",
            "t|\"char\"",
        ),
        (
            "SELECT wal_bytes >= 0, pg_typeof(wal_bytes) FROM pg_stat_wal",
            "t|numeric",
        ),
    ] {
        assert_eq!(ok(&mut s, sql), [want], "{sql}");
    }
}
