//! 9.2.0 — a foreign key is checked after the row's CHECK, row security
//! and uniqueness, as on PostgreSQL 18.6, which checks it once the row is
//! in. SPG checked it first, so a row breaking both a CHECK and its key
//! was reported for the key, and a row `ON CONFLICT DO NOTHING` skips
//! was refused for a key PostgreSQL never looks at.

use crate::common;
use crate::e2e_drop_column_920::{err, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

const FK: &str =
    "23503 insert or update on table \"a\" violates foreign key constraint \"a_w_fkey\"";
const CHECK: &str = "23514 new row for relation \"a\" violates check constraint \"a_w_check\"";
const PKEY: &str = "23505 duplicate key value violates unique constraint \"a_pkey\"";

#[test]
fn a_foreign_key_is_checked_last() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = common::ChildGuard(child);
    for sql in [
        "CREATE TABLE p(k int PRIMARY KEY)",
        "INSERT INTO p VALUES (1), (2)",
        "CREATE TABLE a(id int PRIMARY KEY, w int CHECK (w > 0) REFERENCES p(k) NOT NULL)",
        "INSERT INTO a VALUES (1, 1)",
        "INSERT INTO a VALUES (2, 2)",
    ] {
        ok(&mut s, sql);
    }
    for (sql, want) in [
        ("INSERT INTO a VALUES (3, -1)", CHECK),
        ("INSERT INTO a VALUES (1, 9)", PKEY),
        ("INSERT INTO a VALUES (3, 9), (4, -1)", CHECK),
        ("UPDATE a SET w = -5 WHERE id = 1", CHECK),
        ("UPDATE a SET id = 1, w = 9 WHERE id = 2", PKEY),
        ("INSERT INTO a VALUES (3, 9)", FK),
    ] {
        assert_eq!(err(&mut s, sql), want, "{sql}");
    }
    assert_eq!(
        ok(&mut s, "INSERT INTO a VALUES (1, 9) ON CONFLICT DO NOTHING"),
        Vec::<String>::new()
    );
    ok(
        &mut s,
        "INSERT INTO a VALUES (1, 9) ON CONFLICT (id) DO NOTHING",
    );
    assert_eq!(ok(&mut s, "SELECT * FROM a ORDER BY 1"), ["1|1", "2|2"]);
}

#[test]
fn row_security_is_checked_before_the_key() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = common::ChildGuard(child);
    for sql in [
        "CREATE TABLE p(k int PRIMARY KEY)",
        "CREATE TABLE r(w int REFERENCES p(k))",
        "ALTER TABLE r ENABLE ROW LEVEL SECURITY",
        "CREATE POLICY pr ON r FOR INSERT WITH CHECK (w < 5)",
        "CREATE ROLE u LOGIN",
        "GRANT INSERT ON r TO u",
        "SET ROLE u",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(
        err(&mut s, "INSERT INTO r VALUES (9)"),
        "42501 new row violates row-level security policy for table \"r\""
    );
}
