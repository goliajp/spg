//! 9.2.0 — `ALTER COLUMN … TYPE … COLLATE` builds the column's indexes
//! again under the new collation.
//!
//! The keys of an index on a text column are encoded by the collation they
//! order under. Changing the column's collation left the entries encoded
//! under the old one, so a probe encoded under the new one found nothing:
//! `WHERE a = 'a'` answered 0 rows and `ORDER BY a` the old order.
//! Expected values are PostgreSQL 18.6's for the same statements.

use crate::e2e_table_locks_920::{connect, err_detail, ok, spawn, unique_dir};
use std::net::TcpStream;

fn rows(s: &mut TcpStream, sql: &str) -> String {
    ok(s, sql).join(",")
}

const SETUP: &[&str] = &[
    "CREATE DOMAIN dc AS text COLLATE \"C\"",
    // a key with its own COLLATE that becomes the column's
    "CREATE TABLE t1 (a text COLLATE \"en_US\")",
    "INSERT INTO t1 VALUES ('a'), ('B')",
    "CREATE INDEX i1 ON t1 (a COLLATE \"C\")",
    "ALTER TABLE t1 ALTER a TYPE text COLLATE \"C\"",
    // a locale to bytes, and bytes to a locale
    "CREATE TABLE t2 (a text COLLATE \"en_US\")",
    "INSERT INTO t2 VALUES ('a'), ('B')",
    "CREATE INDEX i2 ON t2 (a)",
    "ALTER TABLE t2 ALTER a TYPE text COLLATE \"C\"",
    "CREATE TABLE t3 (a text COLLATE \"C\")",
    "INSERT INTO t3 VALUES ('a'), ('B'), ('b')",
    "CREATE INDEX i3 ON t3 (a)",
    "ALTER TABLE t3 ALTER a TYPE text COLLATE \"en_US\"",
    // composite and expression keys
    "CREATE TABLE t4 (a text COLLATE \"en_US\", b int)",
    "INSERT INTO t4 VALUES ('a', 1), ('B', 2), ('b', 3)",
    "CREATE INDEX i4 ON t4 (a, b)",
    "ALTER TABLE t4 ALTER a TYPE text COLLATE \"C\"",
    "CREATE TABLE t5 (a text COLLATE \"en_US\")",
    "INSERT INTO t5 VALUES ('a'), ('B')",
    "CREATE INDEX i5 ON t5 (lower(a))",
    "ALTER TABLE t5 ALTER a TYPE text COLLATE \"C\"",
    // primary key and unique constraint
    "CREATE TABLE t6 (a text COLLATE \"en_US\" PRIMARY KEY)",
    "INSERT INTO t6 VALUES ('a'), ('B')",
    "ALTER TABLE t6 ALTER a TYPE text COLLATE \"C\"",
    "CREATE TABLE t7 (a text COLLATE \"en_US\" UNIQUE)",
    "INSERT INTO t7 VALUES ('a'), ('B')",
    "ALTER TABLE t7 ALTER a TYPE text COLLATE \"C\"",
    // a type change that carries the collation change, and a domain's collation
    "CREATE TABLE t8 (a varchar(10) COLLATE \"en_US\")",
    "INSERT INTO t8 VALUES ('a'), ('B')",
    "CREATE INDEX i8 ON t8 (a)",
    "ALTER TABLE t8 ALTER a TYPE text COLLATE \"C\"",
    "CREATE TABLE t9 (a text COLLATE \"en_US\")",
    "INSERT INTO t9 VALUES ('a'), ('B')",
    "CREATE INDEX i9 ON t9 (a)",
    "ALTER TABLE t9 ALTER a TYPE varchar(20) COLLATE \"C\"",
    "CREATE TABLE t10 (a text COLLATE \"en_US\")",
    "INSERT INTO t10 VALUES ('a'), ('B')",
    "CREATE INDEX i10 ON t10 (a)",
    "ALTER TABLE t10 ALTER a TYPE dc",
];

fn check(s: &mut TcpStream, round: &str) {
    ok(s, "SET enable_seqscan = off");
    for t in ["t1", "t2", "t6", "t7", "t8", "t9", "t10"] {
        let sql = format!("SELECT count(*) FROM {t} WHERE a = 'a'");
        assert_eq!(rows(s, &sql), "1", "{round}: {sql}");
        let sql = format!("SELECT a FROM {t} ORDER BY a");
        assert_eq!(rows(s, &sql), "B,a", "{round}: {sql}");
        let sql = format!("SELECT a FROM {t} ORDER BY a LIMIT 1");
        assert_eq!(rows(s, &sql), "B", "{round}: {sql}");
    }
    for (sql, want) in [
        ("SELECT a FROM t2 WHERE a > 'B' ORDER BY a", "a"),
        ("SELECT count(*) FROM t3 WHERE a = 'a'", "1"),
        ("SELECT a FROM t3 ORDER BY a", "a,b,B"),
        ("SELECT a FROM t3 ORDER BY a DESC LIMIT 1", "B"),
        ("SELECT a FROM t3 WHERE a < 'b' ORDER BY a", "a"),
        ("SELECT b FROM t4 WHERE a = 'a' AND b = 1", "1"),
        ("SELECT a FROM t5 WHERE lower(a) = 'b'", "B"),
    ] {
        assert_eq!(rows(s, sql), want, "{round}: {sql}");
    }
    ok(s, "RESET enable_seqscan");
}

fn check_unique(s: &mut TcpStream) {
    for (sql, index, key) in [
        ("INSERT INTO t6 VALUES ('a')", "t6_pkey", "a"),
        ("INSERT INTO t7 VALUES ('B')", "t7_a_key", "B"),
    ] {
        assert_eq!(
            err_detail(s, sql),
            (
                format!("23505 duplicate key value violates unique constraint \"{index}\""),
                format!("Key (a)=({key}) already exists.")
            ),
            "{sql}"
        );
    }
}

#[test]
fn a_collation_change_builds_the_columns_indexes_again() {
    let dir = unique_dir();
    let (mut child, addr) = spawn(&dir);
    let mut s = connect(&addr);
    for sql in SETUP {
        ok(&mut s, sql);
    }
    check(&mut s, "after ALTER");
    check_unique(&mut s);
    // the rebuilt keys survive SIGKILL, first from the log, then from a checkpoint
    child.kill().unwrap();
    child.wait().unwrap();
    let (mut child, addr) = spawn(&dir);
    let mut s = connect(&addr);
    check(&mut s, "replayed");
    ok(&mut s, "CHECKPOINT");
    child.kill().unwrap();
    child.wait().unwrap();
    let (mut child, addr) = spawn(&dir);
    let mut s = connect(&addr);
    check(&mut s, "checkpointed");
    check_unique(&mut s);
    child.kill().unwrap();
    child.wait().unwrap();
}

/// What the released 9.1.0 image left after SIGKILL, with every index on
/// `t1`, `t2`, `t3` still keyed under the collation the ALTER replaced:
///
/// ```text
///   CREATE TABLE t1 (a text COLLATE "en_US"); CREATE INDEX i1 ON t1 (a COLLATE "C")
///   CREATE TABLE t2 (a text COLLATE "en_US" PRIMARY KEY)
///   CREATE TABLE t3 (a text COLLATE "en_US"); CREATE INDEX i3 ON t3 (a)
///   rows 'a', 'B' in each, then ALTER TABLE tN ALTER a TYPE text COLLATE "C"
/// ```
///
/// `910-ckpt` checkpointed at the end, `910-wal` never did. REINDEX builds
/// the keys again, and a replay after SIGKILL does too.
#[test]
fn reindex_repairs_keys_an_older_release_left_under_the_old_collation() {
    let fixtures = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../xtests/upgrade-fixtures/alter-collation-rekey");
    let counts = "SELECT (SELECT count(*) FROM t1 WHERE a = 'a'), \
                  (SELECT count(*) FROM t2 WHERE a = 'a'), \
                  (SELECT count(*) FROM t3 WHERE a = 'a')";
    for case in ["910-ckpt", "910-wal"] {
        let dir = unique_dir();
        crate::e2e_comments_920::copy_dir(&fixtures.join(case), &dir);
        let (mut child, addr) = spawn(&dir);
        let mut s = connect(&addr);
        ok(&mut s, "SET enable_seqscan = off");
        eprintln!("{case} as opened: {}", rows(&mut s, counts));
        for t in ["t1", "t2", "t3"] {
            ok(&mut s, &format!("REINDEX TABLE {t}"));
        }
        assert_eq!(rows(&mut s, counts), "1|1|1", "{case}");
        child.kill().unwrap();
        child.wait().unwrap();
        let (mut child, addr) = spawn(&dir);
        let mut s = connect(&addr);
        ok(&mut s, "SET enable_seqscan = off");
        assert_eq!(rows(&mut s, counts), "1|1|1", "{case} replayed");
        for t in ["t1", "t2", "t3"] {
            let sql = format!("SELECT a FROM {t} ORDER BY a");
            assert_eq!(rows(&mut s, &sql), "B,a", "{case}: {sql}");
        }
        let sql = "INSERT INTO t2 VALUES ('a')";
        let want = "23505 duplicate key value violates unique constraint \"t2_pkey\"";
        assert_eq!(err_detail(&mut s, sql).0, want, "{case}");
        child.kill().unwrap();
        child.wait().unwrap();
    }
}

/// Dropping the primary key of a column whose collation changed leaves no
/// index behind keyed under the old collation. 9.1.0 answered 0 here: the
/// dropped key's index stayed and still held the old keys. Either change
/// alone keeps it right: the ALTER builds the index again, and the DROP
/// takes it with the constraint.
#[test]
fn a_dropped_primary_key_leaves_nothing_under_the_old_collation() {
    let dir = unique_dir();
    let (mut child, addr) = spawn(&dir);
    let mut s = connect(&addr);
    for sql in [
        "CREATE TABLE t (a text COLLATE \"en_US\" PRIMARY KEY)",
        "INSERT INTO t VALUES ('a'), ('B')",
        "ALTER TABLE t ALTER a TYPE text COLLATE \"C\"",
        "ALTER TABLE t DROP CONSTRAINT t_pkey",
    ] {
        ok(&mut s, sql);
    }
    for round in ["after DROP CONSTRAINT", "replayed"] {
        ok(&mut s, "SET enable_seqscan = off");
        let sql = "SELECT count(*) FROM t WHERE a = 'a'";
        assert_eq!(rows(&mut s, sql), "1", "{round}");
        assert_eq!(rows(&mut s, "SELECT a FROM t ORDER BY a"), "B,a", "{round}");
        ok(&mut s, "RESET enable_seqscan");
        assert_eq!(rows(&mut s, sql), "1", "{round}");
        child.kill().unwrap();
        child.wait().unwrap();
        let (c, addr) = spawn(&dir);
        child = c;
        s = connect(&addr);
    }
    child.kill().unwrap();
    child.wait().unwrap();
}
