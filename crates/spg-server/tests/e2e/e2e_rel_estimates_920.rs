//! 9.2.0 — `pg_class.reltuples` is what ANALYZE, VACUUM or an index build
//! last measured, not the count now.
//!
//! SPG counted the rows on every read: a table nothing had measured
//! answered its row count where PostgreSQL answers -1, deleted rows were
//! still counted after ANALYZE, every index answered 0 and TRUNCATE
//! answered 0. The expected values below are PostgreSQL 18.6's, measured
//! with the same statements.

use crate::e2e_table_locks_920::{connect, ok, q, spawn, unique_dir};
use std::net::TcpStream;

fn tuples(s: &mut TcpStream, rel: &str) -> String {
    ok(
        s,
        &format!("SELECT reltuples FROM pg_class WHERE relname = '{rel}'"),
    )
    .join(",")
}

fn pages_and_tuples(s: &mut TcpStream, rel: &str) -> String {
    ok(
        s,
        &format!("SELECT relpages, reltuples FROM pg_class WHERE relname = '{rel}'"),
    )
    .join(",")
}

fn server() -> (std::process::Child, TcpStream, std::path::PathBuf) {
    let dir = unique_dir();
    let (child, addr) = spawn(&dir);
    (child, connect(&addr), dir)
}

#[test]
fn a_table_nothing_has_measured_answers_minus_one() {
    let (mut child, mut s, _dir) = server();
    ok(&mut s, "CREATE TABLE t (a int)");
    assert_eq!(pages_and_tuples(&mut s, "t"), "0|-1");
    ok(&mut s, "INSERT INTO t SELECT generate_series(1, 1000)");
    assert_eq!(pages_and_tuples(&mut s, "t"), "0|-1");
    ok(
        &mut s,
        "CREATE TABLE c AS SELECT generate_series(1, 10) AS a",
    );
    assert_eq!(tuples(&mut s, "c"), "-1");
    child.kill().unwrap();
}

#[test]
fn an_index_build_measures_the_index_and_its_table() {
    let (mut child, mut s, _dir) = server();
    ok(&mut s, "CREATE TABLE e (a int PRIMARY KEY)");
    // an empty table nothing has measured stays unmeasured
    assert_eq!(tuples(&mut s, "e"), "-1");
    assert_eq!(tuples(&mut s, "e_pkey"), "0");
    ok(&mut s, "CREATE TABLE t (a int)");
    ok(&mut s, "INSERT INTO t SELECT generate_series(1, 1000)");
    ok(&mut s, "CREATE INDEX t_a ON t (a)");
    ok(&mut s, "CREATE INDEX t_p ON t (a) WHERE a < 10");
    assert_eq!(tuples(&mut s, "t"), "1000");
    assert_eq!(tuples(&mut s, "t_a"), "1000");
    assert_eq!(tuples(&mut s, "t_p"), "9");
    ok(&mut s, "CREATE TABLE k (a int)");
    ok(&mut s, "INSERT INTO k SELECT generate_series(1, 50)");
    ok(&mut s, "ALTER TABLE k ADD PRIMARY KEY (a)");
    assert_eq!(tuples(&mut s, "k"), "50");
    assert_eq!(tuples(&mut s, "k_pkey"), "50");
    child.kill().unwrap();
}

#[test]
fn analyze_counts_the_rows_left_and_nothing_else_moves_the_count() {
    let (mut child, mut s, _dir) = server();
    ok(&mut s, "CREATE TABLE t (a int)");
    ok(&mut s, "CREATE INDEX t_a ON t (a)");
    ok(&mut s, "CREATE INDEX t_p ON t (a) WHERE a < 10");
    ok(&mut s, "INSERT INTO t SELECT generate_series(1, 1000)");
    ok(&mut s, "ANALYZE t");
    assert_eq!(tuples(&mut s, "t"), "1000");
    ok(&mut s, "DELETE FROM t WHERE a > 500");
    assert_eq!(tuples(&mut s, "t"), "1000");
    ok(&mut s, "ANALYZE t");
    assert_eq!(tuples(&mut s, "t"), "500");
    assert_eq!(tuples(&mut s, "t_a"), "500");
    assert_eq!(tuples(&mut s, "t_p"), "9");
    // renames and a column added in place keep what was measured
    ok(&mut s, "INSERT INTO t SELECT generate_series(1, 70)");
    ok(&mut s, "ALTER INDEX t_a RENAME TO t_b");
    ok(&mut s, "ALTER TABLE t RENAME TO u");
    ok(&mut s, "ALTER TABLE u ADD COLUMN c int");
    assert_eq!(tuples(&mut s, "u"), "500");
    assert_eq!(tuples(&mut s, "t_b"), "500");
    child.kill().unwrap();
}

#[test]
fn truncate_forgets_what_was_measured() {
    let (mut child, mut s, _dir) = server();
    ok(&mut s, "CREATE TABLE t (a int)");
    ok(&mut s, "INSERT INTO t SELECT generate_series(1, 100)");
    ok(&mut s, "CREATE INDEX t_a ON t (a)");
    ok(&mut s, "CREATE INDEX t_r ON t USING brin (a)");
    assert_eq!(tuples(&mut s, "t"), "100");
    ok(&mut s, "TRUNCATE t");
    assert_eq!(pages_and_tuples(&mut s, "t"), "0|-1");
    assert_eq!(pages_and_tuples(&mut s, "t_a"), "0|-1");
    assert_eq!(tuples(&mut s, "t_r"), "1");
    child.kill().unwrap();
}

#[test]
fn a_measurement_stands_when_its_transaction_rolls_back() {
    let (mut child, mut s, _dir) = server();
    ok(&mut s, "CREATE TABLE r (a int)");
    ok(&mut s, "INSERT INTO r SELECT generate_series(1, 50)");
    ok(&mut s, "BEGIN");
    ok(&mut s, "ANALYZE r");
    ok(&mut s, "ROLLBACK");
    assert_eq!(tuples(&mut s, "r"), "50");
    ok(&mut s, "CREATE TABLE r2 (a int)");
    ok(&mut s, "INSERT INTO r2 SELECT generate_series(1, 50)");
    ok(&mut s, "BEGIN");
    ok(&mut s, "CREATE INDEX r2_a ON r2 (a)");
    ok(&mut s, "ROLLBACK");
    assert_eq!(tuples(&mut s, "r2"), "50");
    assert_eq!(tuples(&mut s, "r2_a"), "");
    child.kill().unwrap();
}

#[test]
fn vacuum_measures_and_leaves_an_index_it_had_nothing_to_clean() {
    let (mut child, mut s, _dir) = server();
    ok(&mut s, "CREATE TABLE u (a int UNIQUE)");
    ok(&mut s, "INSERT INTO u VALUES (1), (2)");
    ok(&mut s, "VACUUM u");
    assert_eq!(tuples(&mut s, "u"), "2");
    assert_eq!(tuples(&mut s, "u_a_key"), "0");
    ok(&mut s, "INSERT INTO u SELECT generate_series(3, 40)");
    ok(&mut s, "DELETE FROM u WHERE a <= 10");
    ok(&mut s, "VACUUM u");
    assert_eq!(tuples(&mut s, "u"), "30");
    assert_eq!(tuples(&mut s, "u_a_key"), "30");
    // the parenthesised options are read, not skipped
    ok(&mut s, "CREATE TABLE v (a int)");
    ok(&mut s, "INSERT INTO v SELECT generate_series(1, 50)");
    ok(&mut s, "VACUUM (ANALYZE false) v");
    assert_eq!(
        ok(
            &mut s,
            "SELECT last_analyze IS NULL FROM pg_stat_user_tables WHERE relname = 'v'"
        ),
        ["t"]
    );
    ok(&mut s, "VACUUM (VERBOSE, ANALYZE) v");
    assert_eq!(
        ok(
            &mut s,
            "SELECT last_analyze IS NULL FROM pg_stat_user_tables WHERE relname = 'v'"
        ),
        ["f"]
    );
    assert_eq!(
        q(&mut s, "VACUUM (bogus) v"),
        Err("42601 unrecognized VACUUM option \"bogus\"".into())
    );
    child.kill().unwrap();
}

#[test]
fn a_rewrite_builds_the_indexes_again_and_a_widened_varchar_does_not() {
    let (mut child, mut s, _dir) = server();
    ok(&mut s, "CREATE TABLE w (a int, v varchar(10))");
    ok(&mut s, "CREATE INDEX w_a ON w (a)");
    ok(
        &mut s,
        "INSERT INTO w SELECT g, g::text FROM generate_series(1, 70) g",
    );
    ok(&mut s, "ALTER TABLE w ALTER COLUMN v TYPE varchar(20)");
    assert_eq!(tuples(&mut s, "w"), "-1");
    assert_eq!(tuples(&mut s, "w_a"), "0");
    ok(&mut s, "ALTER TABLE w ALTER COLUMN a TYPE bigint");
    assert_eq!(tuples(&mut s, "w"), "70");
    assert_eq!(tuples(&mut s, "w_a"), "70");
    // with no index to build, a rewrite measures nothing
    ok(&mut s, "CREATE TABLE n (a int)");
    ok(&mut s, "INSERT INTO n SELECT generate_series(1, 50)");
    ok(&mut s, "ALTER TABLE n ALTER COLUMN a TYPE bigint");
    assert_eq!(tuples(&mut s, "n"), "-1");
    ok(&mut s, "VACUUM FULL n");
    assert_eq!(tuples(&mut s, "n"), "50");
    child.kill().unwrap();
}

#[test]
fn a_partitioned_table_counts_its_partitions() {
    let (mut child, mut s, _dir) = server();
    ok(&mut s, "CREATE TABLE p (a int) PARTITION BY RANGE (a)");
    ok(
        &mut s,
        "CREATE TABLE p1 PARTITION OF p FOR VALUES FROM (0) TO (1000)",
    );
    ok(&mut s, "CREATE INDEX p_a ON p (a)");
    assert_eq!(pages_and_tuples(&mut s, "p"), "0|-1");
    ok(&mut s, "INSERT INTO p SELECT generate_series(0, 999)");
    ok(&mut s, "ANALYZE p");
    assert_eq!(pages_and_tuples(&mut s, "p"), "-1|1000");
    assert_eq!(tuples(&mut s, "p1"), "1000");
    child.kill().unwrap();
}

#[test]
fn a_measurement_survives_a_restart() {
    let (mut child, mut s, dir) = server();
    ok(&mut s, "CREATE TABLE t (a int)");
    ok(&mut s, "CREATE TABLE never (a int)");
    ok(&mut s, "INSERT INTO t SELECT generate_series(1, 300)");
    ok(&mut s, "CREATE INDEX t_p ON t (a) WHERE a < 10");
    ok(&mut s, "ANALYZE t");
    // what the restart finds for `t` comes from the image, not from
    // statements run again
    ok(&mut s, "CHECKPOINT");
    ok(&mut s, "INSERT INTO t SELECT generate_series(1, 300)");
    ok(&mut s, "INSERT INTO never VALUES (1)");
    ok(&mut s, "CREATE TABLE r (a int)");
    ok(&mut s, "INSERT INTO r SELECT generate_series(1, 50)");
    ok(&mut s, "BEGIN");
    ok(&mut s, "ANALYZE r");
    ok(&mut s, "ROLLBACK");
    child.kill().unwrap();
    child.wait().unwrap();
    let (mut child, addr) = spawn(&dir);
    let mut s = connect(&addr);
    assert_eq!(tuples(&mut s, "t"), "300");
    assert_eq!(tuples(&mut s, "t_p"), "9");
    assert_eq!(tuples(&mut s, "never"), "-1");
    assert_eq!(tuples(&mut s, "r"), "50");
    child.kill().unwrap();
}
