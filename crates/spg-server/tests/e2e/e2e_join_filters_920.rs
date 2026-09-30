//! 9.2.0 — a WHERE condition on the right side of a comma join is kept.
//!
//! `FROM a, b WHERE b.x = …` pushed the condition onto `b`'s scan, took it
//! out of the WHERE applied afterwards, and — when `b` had more than a few
//! hundred rows and no join key to seek by — scanned `b` whole without it:
//! every pair came back, the condition silently gone. `INSERT … SELECT`
//! (and every statement checked the same way) from a system catalog was
//! refused, naming an internal relation. Expected values are PostgreSQL
//! 18.6's for the same statements.

use crate::e2e_drop_column_920::{one, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn a_condition_on_the_right_of_a_comma_join_filters() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE TABLE u (x text, n int)",
        "INSERT INTO u VALUES ('b', 1), ('B', 2), ('a', 3)",
        "CREATE TABLE w2 (k int, t text)",
        "INSERT INTO w2 SELECT g, 'n' || (g % 7) FROM generate_series(1, 2000) g",
    ] {
        ok(&mut s, sql);
    }
    for (sql, want) in [
        ("SELECT count(*) FROM u, w2 WHERE w2.t = 'n1'", "858"),
        ("SELECT count(*) FROM u, w2 WHERE w2.k <= 100", "300"),
        (
            "SELECT count(*) FROM u, w2 WHERE w2.t = 'n1' AND w2.k <= 100",
            "45",
        ),
        (
            "SELECT count(*) FROM u, w2 WHERE u.n = 1 AND w2.t = 'n1'",
            "286",
        ),
        (
            "SELECT count(*) FROM u CROSS JOIN w2 WHERE w2.t = 'n1'",
            "858",
        ),
        ("SELECT count(*) FROM w2, u WHERE w2.t = 'n1'", "858"),
        (
            "SELECT count(*) FROM u, pg_attribute a \
             WHERE a.attrelid = 'u'::regclass AND a.attname = 'x'",
            "3",
        ),
        (
            "SELECT string_agg(u.x, ',' ORDER BY u.x COLLATE \"C\") FROM u, w2 WHERE w2.k = 7",
            "B,a,b",
        ),
    ] {
        assert_eq!(one(&mut s, sql), want, "{sql}");
    }
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn a_system_catalog_is_a_source_like_any_relation() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE TABLE w (attrelid oid, attname text)",
        "INSERT INTO w SELECT oid, relname FROM pg_class WHERE relname = 'pg_class'",
        "INSERT INTO w SELECT attrelid, attname FROM pg_attribute \
         WHERE attrelid = 'pg_class'::regclass AND attname = 'relkind'",
        "UPDATE w SET attname = c.relname || '!' FROM pg_class c \
         WHERE c.oid = w.attrelid AND w.attname = 'relkind'",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(
        one(
            &mut s,
            "SELECT string_agg(attname, ',' ORDER BY attname) FROM w"
        ),
        "pg_class,pg_class!"
    );
    child.kill().unwrap();
    child.wait().unwrap();
}
