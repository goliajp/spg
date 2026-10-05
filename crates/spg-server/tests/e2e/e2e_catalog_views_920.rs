//! 9.2.0 — the 33 pg_catalog views PostgreSQL 18.6 has and SPG answered
//! "does not exist" for: each is in `pg_class` at PostgreSQL's oid, has
//! PostgreSQL's columns, answers a query, and holds what SPG can say
//! (its tables, indexes, sequences, extensions, sessions and databases,
//! the wait events PostgreSQL lists). Three views SPG already had took
//! PostgreSQL's column types (`relid` an oid, the names `name`) and
//! `pg_stat_user_indexes` its missing `last_idx_scan`. Expected values
//! are PostgreSQL 18.6's.

use crate::e2e_drop_column_920::{one, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

const VIEWS: [(&str, i64); 33] = [
    ("pg_aios", 12355),
    ("pg_available_extension_versions", 12085),
    ("pg_available_extensions", 12081),
    ("pg_backend_memory_contexts", 12142),
    ("pg_config", 12130),
    ("pg_cursors", 12077),
    ("pg_stat_all_indexes", 12187),
    ("pg_stat_all_tables", 12146),
    ("pg_stat_database_conflicts", 12275),
    ("pg_stat_gssapi", 12257),
    ("pg_stat_progress_basebackup", 12329),
    ("pg_stat_progress_cluster", 12319),
    ("pg_stat_progress_copy", 12333),
    ("pg_stat_recovery_prefetch", 12244),
    ("pg_stat_replication_slots", 12266),
    ("pg_stat_ssl", 12253),
    ("pg_stat_subscription", 12248),
    ("pg_stat_sys_indexes", 12192),
    ("pg_stat_sys_tables", 12156),
    ("pg_stat_wal_receiver", 12240),
    ("pg_stat_xact_all_tables", 12151),
    ("pg_stat_xact_sys_tables", 12161),
    ("pg_stat_xact_user_functions", 12284),
    ("pg_stat_xact_user_tables", 12170),
    ("pg_statio_all_indexes", 12200),
    ("pg_statio_all_sequences", 12213),
    ("pg_statio_all_tables", 12174),
    ("pg_statio_sys_indexes", 12205),
    ("pg_statio_sys_sequences", 12218),
    ("pg_statio_sys_tables", 12179),
    ("pg_statio_user_indexes", 12209),
    ("pg_statio_user_sequences", 12222),
    ("pg_wait_events", 12351),
];

fn shape(s: &mut std::net::TcpStream, view: &str) -> String {
    one(
        s,
        &format!(
            "SELECT string_agg(attname || ':' || format_type(atttypid, atttypmod), ',' \
             ORDER BY attnum) FROM pg_attribute WHERE attrelid = 'pg_catalog.{view}'::regclass \
             AND attnum > 0"
        ),
    )
}

#[test]
fn every_view_is_listed_and_answers() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for (view, oid) in VIEWS {
        assert_eq!(
            one(
                &mut s,
                &format!(
                    "SELECT oid::text || ' ' || relkind::text FROM pg_class WHERE relname = '{view}'"
                )
            ),
            format!("{oid} v"),
            "{view}"
        );
        ok(&mut s, &format!("SELECT * FROM pg_catalog.{view}"));
    }
    for (view, want) in [
        (
            "pg_stat_ssl",
            "pid:integer,ssl:boolean,version:text,cipher:text,bits:integer,client_dn:text,client_serial:numeric,issuer_dn:text",
        ),
        ("pg_wait_events", "type:text,name:text,description:text"),
        (
            "pg_stat_wal_receiver",
            "pid:integer,status:text,receive_start_lsn:pg_lsn,receive_start_tli:integer,written_lsn:pg_lsn,flushed_lsn:pg_lsn,received_tli:integer,last_msg_send_time:timestamp with time zone,last_msg_receipt_time:timestamp with time zone,latest_end_lsn:pg_lsn,latest_end_time:timestamp with time zone,slot_name:text,sender_host:text,sender_port:integer,conninfo:text",
        ),
        (
            "pg_statio_user_sequences",
            "relid:oid,schemaname:name,relname:name,blks_read:bigint,blks_hit:bigint",
        ),
        (
            "pg_stat_user_indexes",
            "relid:oid,indexrelid:oid,schemaname:name,relname:name,indexrelname:name,idx_scan:bigint,last_idx_scan:timestamp with time zone,idx_tup_read:bigint,idx_tup_fetch:bigint",
        ),
        (
            "pg_statio_user_tables",
            "relid:oid,schemaname:name,relname:name,heap_blks_read:bigint,heap_blks_hit:bigint,idx_blks_read:bigint,idx_blks_hit:bigint,toast_blks_read:bigint,toast_blks_hit:bigint,tidx_blks_read:bigint,tidx_blks_hit:bigint",
        ),
    ] {
        assert_eq!(shape(&mut s, view), want, "{view}");
    }
    assert_eq!(
        one(
            &mut s,
            "SELECT format_type(atttypid, NULL) FROM pg_attribute \
             WHERE attrelid = 'pg_stat_user_tables'::regclass AND attname = 'relid'"
        ),
        "oid"
    );
    let _ = child.kill();
}

#[test]
fn the_views_hold_what_spg_can_say() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    ok(&mut s, "CREATE TABLE cvt (a int PRIMARY KEY)");
    ok(&mut s, "CREATE SEQUENCE cvs");
    for (sql, want) in [
        (
            "SELECT count(*), count(DISTINCT type) FROM pg_wait_events",
            "274|9",
        ),
        (
            "SELECT description FROM pg_wait_events WHERE type = 'IO' AND name = 'WalWrite'",
            "Waiting for a write to a WAL file",
        ),
        (
            "SELECT name, default_version, installed_version FROM pg_available_extensions \
             WHERE name = 'plpgsql'",
            "plpgsql|1.0|1.0",
        ),
        (
            "SELECT name, version, installed FROM pg_available_extension_versions WHERE name = 'plpgsql'",
            "plpgsql|1.0|t",
        ),
        (
            "SELECT confl_lock FROM pg_stat_database_conflicts WHERE datname = current_database()",
            "0",
        ),
        (
            "SELECT string_agg(schemaname || '.' || relname, ' ' ORDER BY relname) \
             FROM pg_stat_all_tables WHERE relname IN ('cvt', 'pg_class')",
            "public.cvt pg_catalog.pg_class",
        ),
        (
            "SELECT schemaname, relname FROM pg_statio_user_sequences WHERE relname = 'cvs'",
            "public|cvs",
        ),
        (
            "SELECT relname, indexrelname FROM pg_statio_user_indexes WHERE relname = 'cvt'",
            "cvt|cvt_pkey",
        ),
        (
            "SELECT count(*) FROM pg_stat_gssapi WHERE pid = pg_backend_pid() AND NOT gss_authenticated",
            "1",
        ),
        (
            "SELECT prefetch, wal_distance FROM pg_stat_recovery_prefetch",
            "0|0",
        ),
    ] {
        assert_eq!(one(&mut s, sql), want, "{sql}");
    }
    let _ = child.kill();
}
