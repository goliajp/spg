//! 9.2.0 — column statistics belong to the table they were taken of.
//!
//! They were filed by table name: a table dropped and made again under
//! the same name had the old one's statistics, a renamed table and a
//! renamed column had none, and ANALYZE sampled rows already deleted.
//! Expected values are PostgreSQL 18.6's for the same statements.

use crate::e2e_table_locks_920::{connect, ok, spawn, unique_dir};
use std::net::TcpStream;

fn one(s: &mut TcpStream, sql: &str) -> String {
    ok(s, sql).join(",")
}

fn stats(s: &mut TcpStream, table: &str) -> String {
    one(
        s,
        &format!(
            "SELECT string_agg(attname || '=' || n_distinct, ',' ORDER BY attname) \
             FROM pg_stats WHERE tablename = '{table}'"
        ),
    )
}

fn server() -> (std::process::Child, TcpStream, std::path::PathBuf) {
    let dir = unique_dir();
    let (child, addr) = spawn(&dir);
    (child, connect(&addr), dir)
}

fn analyzed(s: &mut TcpStream) {
    ok(s, "CREATE TABLE t (a int, b text)");
    ok(
        s,
        "INSERT INTO t SELECT g, 'x' || (g % 5) FROM generate_series(1, 100) g",
    );
    ok(s, "ANALYZE t");
    assert_eq!(stats(s, "t"), "a=-1,b=5");
}

#[test]
fn a_table_made_again_under_the_name_has_none() {
    let (mut child, mut s, _dir) = server();
    analyzed(&mut s);
    ok(&mut s, "DROP TABLE t");
    ok(&mut s, "CREATE TABLE t (a int, b text)");
    assert_eq!(stats(&mut s, "t"), "NULL");
    child.kill().unwrap();
}

#[test]
fn a_rename_keeps_them_and_a_rolled_back_drop_too() {
    let (mut child, mut s, _dir) = server();
    analyzed(&mut s);
    ok(&mut s, "ALTER TABLE t RENAME TO u");
    assert_eq!(stats(&mut s, "u"), "a=-1,b=5");
    ok(&mut s, "ALTER TABLE u RENAME COLUMN a TO aa");
    assert_eq!(stats(&mut s, "u"), "aa=-1,b=5");
    ok(&mut s, "ALTER TABLE u DROP COLUMN b");
    assert_eq!(stats(&mut s, "u"), "aa=-1");
    // a column added under the dropped one's name has none
    ok(&mut s, "ALTER TABLE u ADD COLUMN b text");
    assert_eq!(stats(&mut s, "u"), "aa=-1");
    ok(&mut s, "BEGIN");
    ok(&mut s, "ALTER TABLE u RENAME TO v");
    ok(&mut s, "ROLLBACK");
    ok(&mut s, "BEGIN");
    ok(&mut s, "DROP TABLE u");
    ok(&mut s, "ROLLBACK");
    assert_eq!(stats(&mut s, "u"), "aa=-1");
    child.kill().unwrap();
}

#[test]
fn deleted_rows_are_not_sampled() {
    let (mut child, mut s, _dir) = server();
    ok(&mut s, "CREATE TABLE d (a int)");
    ok(
        &mut s,
        "INSERT INTO d SELECT g FROM generate_series(1, 100) g",
    );
    ok(&mut s, "DELETE FROM d WHERE a > 10");
    ok(&mut s, "ANALYZE d");
    assert_eq!(
        one(
            &mut s,
            "SELECT n_distinct || '/' || (histogram_bounds::text::int[])[array_length(histogram_bounds::text::int[], 1)] \
             FROM pg_stats WHERE tablename = 'd'"
        ),
        "-1/10"
    );
    child.kill().unwrap();
}

#[test]
fn they_survive_a_restart() {
    let (mut child, mut s, dir) = server();
    analyzed(&mut s);
    ok(&mut s, "CHECKPOINT");
    ok(&mut s, "ALTER TABLE t RENAME TO u");
    child.kill().unwrap();
    child.wait().unwrap();
    let (mut child, addr) = spawn(&dir);
    let mut s = connect(&addr);
    assert_eq!(stats(&mut s, "u"), "a=-1,b=5");
    child.kill().unwrap();
}
