//! 9.2.0 — the assignment rule of `e2e_assignment_casts_920` for a column
//! default, which PostgreSQL judges when the default is given, and for a
//! column of an enum or a domain, and where the refusal points. SPG accepted `DEFAULT '7'::text` on an
//! integer column and refused `DEFAULT 5` on a text one. Expected values
//! are PostgreSQL 18.6's.

use crate::e2e_assignment_casts_920::refused;
use crate::e2e_drop_column_920::{err, one, start};
use crate::e2e_error_position_900::{field, query};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn a_default_must_fit_its_column_when_it_is_given() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    let refused = |col: &str| {
        format!("42804 column \"{col}\" is of type integer but default expression is of type text")
    };
    assert_eq!(
        err(&mut s, "CREATE TABLE ce2 (k int DEFAULT '7'::text)"),
        refused("k")
    );
    assert_eq!(
        err(&mut s, "CREATE TABLE ce2 (k int DEFAULT 'x'::text)"),
        refused("k")
    );
    ok(&mut s, "CREATE TABLE ce5 (k int)");
    assert_eq!(
        err(&mut s, "ALTER TABLE ce5 ADD COLUMN m int DEFAULT '1'::text"),
        refused("m")
    );
    assert_eq!(
        err(
            &mut s,
            "ALTER TABLE ce5 ALTER COLUMN k SET DEFAULT '1'::text"
        ),
        refused("k")
    );
    ok(
        &mut s,
        "CREATE TABLE ce3 (k int DEFAULT 7.9, t text DEFAULT 5)",
    );
    ok(&mut s, "ALTER TABLE ce3 ADD COLUMN y text DEFAULT 2.5");
    ok(&mut s, "ALTER TABLE ce3 ADD COLUMN z int");
    ok(&mut s, "ALTER TABLE ce3 ALTER COLUMN z SET DEFAULT 3.5");
    ok(&mut s, "INSERT INTO ce3 DEFAULT VALUES");
    assert_eq!(one(&mut s, "SELECT k, t, y, z FROM ce3"), "8|5|2.5|4");
    // shown as written
    assert_eq!(
        one(
            &mut s,
            "SELECT string_agg(column_default, ' ' ORDER BY ordinal_position) \
             FROM information_schema.columns WHERE table_name = 'ce3'"
        ),
        "7.9 5 2.5 3.5"
    );
    let _ = child.kill();
}

#[test]
fn an_enum_or_domain_column_takes_what_its_type_takes() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE TYPE mood AS ENUM ('ok', 'bad')",
        "CREATE DOMAIN pos AS int CHECK (VALUE > 0)",
        "CREATE TABLE ud (m mood, p pos)",
        "INSERT INTO ud VALUES ('ok', 5), ('bad'::mood, 6::bigint), (NULL, 7.6)",
        "INSERT INTO ud (p) SELECT 8.5",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(
        err(&mut s, "INSERT INTO ud (m) VALUES ('ok'::text)"),
        refused("m", "mood", "text")
    );
    assert_eq!(
        err(&mut s, "INSERT INTO ud (p) VALUES ('5'::text)"),
        refused("p", "pos", "text")
    );
    assert_eq!(
        one(&mut s, "SELECT string_agg(p::text, ',' ORDER BY p) FROM ud"),
        "5,6,8,9"
    );
    let _ = child.kill();
}

#[test]
fn a_value_of_a_type_made_here_is_judged_by_that_type() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE TYPE mood AS ENUM ('ok', 'bad')",
        "CREATE DOMAIN lbl AS text",
        "CREATE DOMAIN pos AS int CHECK (VALUE > 0)",
        "CREATE TYPE pair AS (a int, b int)",
        "CREATE TABLE ut (i int, t text, m mood, l lbl, p pos)",
        "INSERT INTO ut (i) VALUES (5::pos)",
        "INSERT INTO ut (t) VALUES ('ok'::mood), ('7'::lbl), (8::pos)",
        "INSERT INTO ut (l) SELECT 5",
        "INSERT INTO ut (l) VALUES (true)",
        "INSERT INTO ut (t) SELECT m FROM ut",
    ] {
        ok(&mut s, sql);
    }
    for (sql, col, to, from) in [
        (
            "INSERT INTO ut (i) VALUES ('ok'::mood)",
            "i",
            "integer",
            "mood",
        ),
        (
            "INSERT INTO ut (i) VALUES ('5'::lbl)",
            "i",
            "integer",
            "lbl",
        ),
        ("INSERT INTO ut (p) VALUES ('5'::lbl)", "p", "pos", "lbl"),
        ("INSERT INTO ut (m) VALUES ('ok'::lbl)", "m", "mood", "lbl"),
        (
            "INSERT INTO ut (i) VALUES (ROW(1, 2)::pair)",
            "i",
            "integer",
            "pair",
        ),
        (
            "INSERT INTO ut (i) SELECT m FROM ut",
            "i",
            "integer",
            "mood",
        ),
    ] {
        assert_eq!(err(&mut s, sql), refused(col, to, from), "{sql}");
    }
    assert_eq!(
        one(
            &mut s,
            "SELECT string_agg(coalesce(i::text, t, l), ',' ORDER BY i, t, l) FROM ut"
        ),
        "5,7,8,ok,5,true"
    );
    let _ = child.kill();
}

/// The refusal points where the value starts: a VALUES cell, a SELECT
/// item, or the value a SET gives the column.
#[test]
fn a_refusal_points_at_the_value() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    ok(
        &mut s,
        "CREATE TABLE ce (i int PRIMARY KEY, t text, n numeric, bo boolean)",
    );
    ok(&mut s, "INSERT INTO ce VALUES (1, 'a', 1, true)");
    ok(&mut s, "CREATE TABLE ca (ia int[], i int, t text)");
    for (sql, at) in [
        ("INSERT INTO ce (i) SELECT '1'::text", "'1'"),
        ("INSERT INTO ce (i) SELECT '1' UNION SELECT '2'", "'1'"),
        ("INSERT INTO ce (i) VALUES ('1'::text)", "'1'"),
        (
            "INSERT INTO ce VALUES (2, 'b'::text, 2, false), ('3'::text, 'c', 3, true)",
            "'3'",
        ),
        (
            "INSERT INTO ce VALUES (1, 'd', 4, true) ON CONFLICT (i) DO UPDATE SET i = 'x'::text",
            "'x'",
        ),
        (
            "MERGE INTO ce USING (SELECT 1 AS k) s ON ce.i = s.k \
             WHEN MATCHED THEN UPDATE SET i = 'y'::text",
            "'y'",
        ),
        (
            "MERGE INTO ce USING (SELECT 9 AS k) s ON ce.i = s.k \
             WHEN NOT MATCHED THEN INSERT (i) VALUES ('9'::text)",
            "'9'",
        ),
        ("UPDATE ce SET (i, t) = ('1'::text, 'x')", "'1'"),
        ("UPDATE ce SET (t, i) = ('x', '1'::text)", "'1'"),
        ("UPDATE ce SET bo = 1", "1"),
        ("INSERT INTO ca (t, i) VALUES ('a', '1'::text)", "'1'"),
        ("INSERT INTO ca (t, i) SELECT 'a', '1'::text", "'1'"),
        ("INSERT INTO ca VALUES (ARRAY[1, 2], '1'::text)", "'1'"),
    ] {
        let msgs = query(&mut s, sql);
        let e = msgs.iter().find(|m| m.ty == b'E').expect(sql);
        let want = (sql.rfind(at).unwrap() + 1).to_string();
        assert_eq!(field(&e.body, b'P'), Some(want), "{sql}");
    }
    let msgs = query(&mut s, "CREATE TABLE ce4 (k int DEFAULT 'x'::text)");
    let e = msgs.iter().find(|m| m.ty == b'E').expect("refused");
    assert_eq!(field(&e.body, b'P'), None, "a default has no position");
    let _ = child.kill();
}
