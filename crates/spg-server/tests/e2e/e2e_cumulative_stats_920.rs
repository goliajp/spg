//! 9.2.0 — the cumulative statistics outlive a clean shutdown and not a
//! crash, and `pg_stat_reset()` starts them again: they were what the log
//! replayed, so a CHECKPOINT lost them and a crash did not, and the reset
//! did nothing. Expected values are PostgreSQL 18.6's.

use std::net::TcpStream;
use std::process::Command;

use crate::e2e_drop_column_920::{one, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

const TABLE: &str = "SELECT analyze_count || ' ' || vacuum_count || ' ' || n_tup_ins || ' ' || \
                     n_mod_since_analyze || ' ' || seq_scan || ' ' || idx_scan || ' ' || \
                     (last_analyze IS NOT NULL) || ' ' || (last_vacuum IS NOT NULL) \
                     FROM pg_stat_user_tables WHERE relname = 't'";
const INDEX: &str = "SELECT idx_scan FROM pg_stat_user_indexes WHERE relname = 't'";

fn work(s: &mut TcpStream) {
    for sql in [
        "CREATE TABLE t (a int PRIMARY KEY)",
        "INSERT INTO t VALUES (1), (2)",
        "ANALYZE t",
        "VACUUM t",
        "INSERT INTO t VALUES (3)",
        "SELECT count(*) FROM t",
        "SELECT a FROM t WHERE a = 1",
    ] {
        ok(s, sql);
    }
}

#[test]
fn a_clean_shutdown_keeps_them_and_a_crash_does_not() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    work(&mut s);
    let (table, index) = (one(&mut s, TABLE), one(&mut s, INDEX));
    assert!(table.starts_with("1 1 3 1 "), "{table}");
    ok(&mut s, "CHECKPOINT");
    drop(s);
    for _ in 0..2 {
        let pid = child.id().to_string();
        let told = Command::new("kill").args(["-TERM", &pid]).status();
        assert!(told.unwrap().success());
        assert!(child.wait().unwrap().success());
        (child, s) = start(&dir);
        assert_eq!(one(&mut s, TABLE), table);
        assert_eq!(one(&mut s, INDEX), index);
        drop(s);
    }
    child.kill().unwrap();
    child.wait().unwrap();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    assert_eq!(one(&mut s, TABLE), "0 0 0 0 0 0 false false");
    assert_eq!(one(&mut s, INDEX), "0");
}

#[test]
fn a_reset_starts_them_again() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    work(&mut s);
    let database = "SELECT (stats_reset IS NULL) || ' ' || tup_inserted FROM pg_stat_database \
                    WHERE datname = current_database()";
    assert_eq!(one(&mut s, database), "true 3");
    ok(
        &mut s,
        "SELECT pg_stat_reset_single_table_counters('t_pkey'::regclass)",
    );
    assert_eq!(one(&mut s, INDEX), "0");
    assert!(one(&mut s, TABLE).starts_with("1 1 3 1 "));
    ok(
        &mut s,
        "SELECT pg_stat_reset_single_table_counters('t'::regclass)",
    );
    assert_eq!(one(&mut s, TABLE), "0 0 0 0 0 0 false false");
    assert_eq!(one(&mut s, database), "true 3");
    ok(&mut s, "SELECT pg_stat_reset()");
    assert_eq!(one(&mut s, database), "false 0");
}
