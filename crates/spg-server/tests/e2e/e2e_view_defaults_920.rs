//! 9.2.0 — a view's column defaults survive a crash and a checkpoint, and
//! a refused default points where PostgreSQL 18.6 points: nowhere for
//! `ALTER … SET DEFAULT`, at the subquery's parenthesis in CREATE TABLE.

use crate::e2e_drop_column_920::{across_restarts, one, start};
use crate::e2e_error_position_900::{field, query};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn a_view_default_survives_a_restart() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    for sql in [
        "CREATE TABLE b (id int, c int DEFAULT 1)",
        "CREATE VIEW v AS SELECT id, c FROM b",
        "ALTER VIEW v ALTER COLUMN c SET DEFAULT 7",
        "ALTER VIEW v RENAME TO v2",
    ] {
        ok(&mut s, sql);
    }
    let mut child = across_restarts(&dir, child, |s| {
        let attrdef = "SELECT pg_get_expr(adbin, adrelid) FROM pg_attrdef \
                       WHERE adrelid = 'v2'::regclass";
        assert_eq!(one(s, attrdef), "7");
    });
    let mut s = crate::e2e_drop_column_920::reconnect(&dir);
    ok(&mut s, "INSERT INTO v2 (id) VALUES (1)");
    assert_eq!(one(&mut s, "SELECT c FROM b"), "7");
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn a_refused_default_points_where_postgres_does() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    ok(&mut s, "CREATE TABLE b (id int, c int)");
    ok(&mut s, "CREATE VIEW v AS SELECT id, c FROM b");
    for sql in [
        "ALTER TABLE b ALTER COLUMN c SET DEFAULT 'x'",
        "ALTER VIEW v ALTER COLUMN c SET DEFAULT 'x'",
        "ALTER TABLE b ALTER COLUMN c SET DEFAULT (SELECT 1)",
    ] {
        let msgs = query(&mut s, sql);
        let e = msgs.iter().find(|m| m.ty == b'E').expect(sql);
        assert_eq!(field(&e.body, b'P'), None, "{sql}");
    }
    let sql = "CREATE TABLE b3 (c int DEFAULT (SELECT 1))";
    let msgs = query(&mut s, sql);
    let e = msgs.iter().find(|m| m.ty == b'E').expect(sql);
    let at = (sql.find("(SELECT").unwrap() + 1).to_string();
    assert_eq!(field(&e.body, b'P'), Some(at));
    child.kill().unwrap();
    child.wait().unwrap();
}
