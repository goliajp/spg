//! 9.2.0 — a table's or view's row type is a column type: `CREATE TABLE w
//! (c tl)` holds rows of `tl`, read field by field, listed as `tl` in
//! `pg_attribute`, kept across restarts, and followed by renames. The
//! relation cannot be dropped, nor a column of it retyped, while such a
//! column exists. SPG answered `type "tl" does not exist`. Expected values
//! are PostgreSQL 18.6's.

use crate::e2e_drop_column_920::{across_restarts, err, one, start};
use crate::e2e_error_position_900::refused;
use crate::e2e_table_locks_920::{err_detail, ok, unique_dir};

#[test]
fn a_relations_row_type_is_a_column_type() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    for sql in [
        "CREATE TABLE tl (a int, b text)",
        "CREATE VIEW vw AS SELECT 1 AS k, 'z'::text AS m",
        "CREATE TABLE w (c tl, d vw)",
        "INSERT INTO w VALUES (ROW(1, 'x'), ROW(2, 'y'))",
        "INSERT INTO w VALUES ('(3,q)', NULL)",
        "UPDATE w SET c = ROW(4, 'u') WHERE (c).a = 3",
    ] {
        ok(&mut s, sql);
    }
    for (sql, want) in [
        (
            "INSERT INTO w VALUES (ROW(1, 'x', 3), NULL)",
            "cannot cast type record to tl",
        ),
        (
            "INSERT INTO w VALUES (ROW('n', 'x'), NULL)",
            "invalid input syntax for type integer: \"n\"",
        ),
        (
            "ALTER TABLE tl ALTER COLUMN a TYPE bigint",
            "cannot alter table \"tl\" because column \"w.c\" uses its row type",
        ),
    ] {
        let e = err(&mut s, sql);
        assert!(e.contains(want), "{sql}: {e}");
    }
    for (sql, what, on) in [
        (
            "DROP TABLE tl",
            "table tl",
            "column c of table w depends on type tl",
        ),
        (
            "DROP VIEW vw",
            "view vw",
            "column d of table w depends on type vw",
        ),
    ] {
        let want = format!("2BP01 cannot drop {what} because other objects depend on it");
        assert_eq!(err_detail(&mut s, sql), (want, on.to_string()), "{sql}");
    }
    ok(&mut s, "ALTER TABLE tl RENAME TO tl2");
    let child = across_restarts(&dir, child, |s| {
        assert_eq!(
            one(
                s,
                "SELECT c, (c).b, (c).a + 1, d, (d).m, pg_typeof(c), pg_typeof(d) FROM w ORDER BY (c).a"
            ),
            "(1,x)|x|2|(2,y)|y|tl2|vw,(4,u)|u|5|NULL|NULL|tl2|vw"
        );
        assert_eq!(
            one(
                s,
                "SELECT format_type(atttypid, atttypmod) FROM pg_attribute \
                 WHERE attrelid = 'w'::regclass AND attnum > 0 ORDER BY attnum"
            ),
            "tl2,vw"
        );
        assert_eq!(one(s, "SELECT (c).* FROM w ORDER BY 1"), "1|x,4|u");
    });
    let mut s = crate::e2e_drop_column_920::reconnect(&dir);
    ok(&mut s, "ALTER TABLE tl2 ADD COLUMN e int");
    assert_eq!(
        one(&mut s, "SELECT c FROM w ORDER BY (c).a"),
        "(1,x,),(4,u,)"
    );
    ok(&mut s, "DROP TABLE tl2 CASCADE");
    assert_eq!(one(&mut s, "SELECT * FROM w ORDER BY 1"), "(2,y),NULL");
    let mut child = child;
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn a_row_type_column_checks_what_it_is_given() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE TABLE tl (a int, b text)",
        "CREATE TABLE w (c tl)",
        "CREATE TABLE w3 (x w)",
        "CREATE TABLE w2 (c tl[])",
        "INSERT INTO w3 VALUES (ROW(ROW(5, 'y')))",
        "INSERT INTO w2 VALUES (ARRAY[ROW(1, 'x')::tl])",
        "INSERT INTO w2 VALUES ('{\"(2,y)\"}')",
    ] {
        ok(&mut s, sql);
    }
    let (_, message, pos) = refused(&mut s, "INSERT INTO w VALUES (ROW(1, 'x', 3))");
    assert_eq!(
        (message.as_str(), pos.as_deref()),
        ("cannot cast type record to tl", Some("23"))
    );
    for sql in [
        "INSERT INTO w3 VALUES (ROW(ROW('n', 'y')))",
        "INSERT INTO w2 VALUES ('{\"(n,y)\"}')",
    ] {
        let (_, message, _) = refused(&mut s, sql);
        assert_eq!(
            message, "invalid input syntax for type integer: \"n\"",
            "{sql}"
        );
    }
    assert_eq!(
        one(&mut s, "SELECT x, (x).c, ((x).c).b FROM w3"),
        "(\"(5,y)\")|(5,y)|y"
    );
    assert_eq!(one(&mut s, "SELECT c FROM w2"), "{\"(1,x)\"},{\"(2,y)\"}");
    child.kill().unwrap();
    child.wait().unwrap();
}

/// The stored rows follow the table's columns: a dropped column's value
/// does not come back under a new column of its name, a renamed column
/// keeps its value, and an array's elements gain and lose the field.
#[test]
fn stored_rows_follow_the_tables_columns() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    for sql in [
        "CREATE TABLE tl (a int, b text, d int)",
        "CREATE TABLE w (c tl)",
        "CREATE TABLE w2 (c tl[])",
        "INSERT INTO w VALUES (ROW(1, 'x', 7))",
        "INSERT INTO w2 VALUES ('{\"(1,x,7)\",\"(2,\\\"y z\\\",8)\"}')",
        "ALTER TABLE tl DROP COLUMN b",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(one(&mut s, "SELECT c FROM w2"), "{\"(1,7)\",\"(2,8)\"}");
    for sql in [
        "ALTER TABLE tl ADD COLUMN b text",
        "ALTER TABLE tl RENAME COLUMN d TO dd",
    ] {
        ok(&mut s, sql);
    }
    let mut child = across_restarts(&dir, child, |s| {
        assert_eq!(one(s, "SELECT c, (c).b, (c).dd FROM w"), "(1,7,)|NULL|7");
        assert_eq!(one(s, "SELECT c FROM w2"), "{\"(1,7,)\",\"(2,8,)\"}");
    });
    child.kill().unwrap();
    child.wait().unwrap();
}
