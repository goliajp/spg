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

#[test]
fn every_write_is_counted_on_the_table_it_reached() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    for sql in [
        "CREATE TABLE st (a int PRIMARY KEY)",
        "CREATE TABLE sc (a int REFERENCES st ON DELETE CASCADE)",
        "CREATE TABLE sp (k int) PARTITION BY LIST (k)",
        "CREATE TABLE sp1 PARTITION OF sp FOR VALUES IN (1)",
        "CREATE TABLE sp2 PARTITION OF sp FOR VALUES IN (2)",
        "INSERT INTO st VALUES (1), (2), (3) RETURNING a",
        "UPDATE st SET a = a + 10 RETURNING a",
        "DELETE FROM st WHERE a = 11 RETURNING a",
        "MERGE INTO st USING (VALUES (12), (50)) s(k) ON a = k WHEN MATCHED THEN DELETE \
         WHEN NOT MATCHED THEN INSERT VALUES (k) RETURNING a",
        "MERGE INTO st USING (VALUES (51), (50)) s(k) ON a = k \
         WHEN NOT MATCHED THEN INSERT VALUES (k) WHEN MATCHED THEN UPDATE SET a = 52",
        "WITH w AS (INSERT INTO st VALUES (60) RETURNING a) SELECT * FROM w",
        "INSERT INTO st VALUES (60), (63) ON CONFLICT (a) DO UPDATE SET a = 61",
        "INSERT INTO st VALUES (63) ON CONFLICT DO NOTHING",
        "INSERT INTO sc VALUES (61), (63)",
        "DELETE FROM st WHERE a = 61",
        "INSERT INTO sp VALUES (1), (2)",
        "UPDATE sp SET k = 2 WHERE k = 1",
        "DELETE FROM sp",
        "CREATE FUNCTION wf() RETURNS int LANGUAGE plpgsql AS 'BEGIN UPDATE st SET a = a WHERE a = 63; \
         INSERT INTO st VALUES (200); RETURN 1; END'",
        "SELECT wf()",
        "INSERT INTO st SELECT g FROM generate_series(300, 304) g",
        "BEGIN",
        "INSERT INTO st VALUES (400)",
        "ROLLBACK",
        "BEGIN",
        "UPDATE st SET a = a WHERE a = 200",
        "COMMIT",
    ] {
        ok(&mut s, sql);
    }
    let counts = "SELECT string_agg(relname || ' ' || n_tup_ins || ' ' || n_tup_upd || ' ' || \
                  n_tup_del, ', ' ORDER BY relname) FROM pg_stat_user_tables";
    assert_eq!(
        one(&mut s, counts),
        "sc 2 0 1, sp 0 0 0, sp1 1 0 1, sp2 2 0 2, st 14 7 3"
    );
}
