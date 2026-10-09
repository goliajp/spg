//! 9.2.0 — a `char(n)[]` / `varchar(n)[]` column keeps its element length:
//! each element written to it is a `char(n)` / `varchar(n)`, blank-padded
//! or refused when too long, and the length survives a restart.
//!
//! The parser dropped `(n)` at the array level, so `char(2)[]` stored
//! `{x,yz}` where PostgreSQL 18.6 stores `{"x ",yz}`, `varchar(3)[]` took
//! any length, `::char(2)[]` cut nothing, and `format_type` could not name
//! the type. Expected values are PostgreSQL 18.6's.

use crate::e2e_drop_column_920::{across_restarts, err, reconnect, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn array_elements_keep_their_declared_length() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    for sql in [
        "CREATE TABLE ca (id int, c char(2)[], v varchar(3)[], b char[], u varchar[])",
        "INSERT INTO ca VALUES (1, '{x,yz}', '{ab,abc}', '{q}', '{long}')",
        "INSERT INTO ca (id, v) VALUES (2, '{\"abc  \"}')",
        "INSERT INTO ca (id, c) VALUES (3, ARRAY['a', 'bc'])",
        "MERGE INTO ca USING (VALUES (4)) s(i) ON false \
         WHEN NOT MATCHED THEN INSERT (id, c) VALUES (s.i, '{q}')",
    ] {
        ok(&mut s, sql);
    }
    for (sql, want) in [
        (
            "INSERT INTO ca (id, v) VALUES (9, '{abcd}')",
            "character varying(3)",
        ),
        ("INSERT INTO ca (id, c) VALUES (9, '{abc}')", "character(2)"),
        ("UPDATE ca SET c = '{xyz}' WHERE id = 1", "character(2)"),
    ] {
        let e = err(&mut s, sql);
        assert!(
            e.contains(&format!("value too long for type {want}")),
            "{sql}: {e}"
        );
    }
    for (sql, want) in [
        (
            r#"SELECT '{x,abc}'::char(2)[], '{abcd}'::varchar(2)[], ARRAY['x']::char(3)[]"#,
            r#"{"x ",ab}|{ab}|{"x  "}"#,
        ),
        (
            "SELECT pg_typeof('{x}'::char(2)[]), pg_typeof('{x}'::varchar[])",
            "character[]|character varying[]",
        ),
        (
            "SELECT c[1] || '|', octet_length(c[1]) FROM ca WHERE id = 1",
            "x||2",
        ),
        (
            "SELECT c = '{x,yz}'::char(2)[], c < '{y}'::char(2)[] FROM ca WHERE id = 1",
            "t|t",
        ),
    ] {
        assert_eq!(ok(&mut s, sql), [want], "{sql}");
    }
    let mut child = across_restarts(&dir, child, |s| {
        for (sql, want) in [
            (
                "SELECT c, v, b, u FROM ca WHERE id = 1",
                vec![r#"{"x ",yz}|{ab,abc}|{q}|{long}"#],
            ),
            ("SELECT v FROM ca WHERE id = 2", vec!["{abc}"]),
            (
                "SELECT c FROM ca WHERE c IS NOT NULL ORDER BY c",
                vec![r#"{"a ",bc}"#, r#"{"q "}"#, r#"{"x ",yz}"#],
            ),
            (
                "SELECT format_type(atttypid, atttypmod), atttypmod FROM pg_attribute \
                 WHERE attrelid = 'ca'::regclass AND attnum > 1 ORDER BY attnum",
                vec![
                    "character(2)[]|6",
                    "character varying(3)[]|7",
                    "character(1)[]|5",
                    "character varying[]|-1",
                ],
            ),
        ] {
            assert_eq!(ok(s, sql), want, "{sql}");
        }
        assert!(
            err(s, "INSERT INTO ca (id, v) VALUES (9, '{abcd}')").contains("character varying(3)")
        );
    });
    let mut s = reconnect(&dir);
    ok(&mut s, "ALTER TABLE ca ALTER COLUMN c TYPE char(4)[]");
    assert_eq!(
        ok(&mut s, "SELECT c FROM ca WHERE id = 1"),
        [r#"{"x   ","yz  "}"#]
    );
    ok(&mut s, "CREATE TABLE cc AS SELECT c, v FROM ca");
    assert_eq!(
        ok(
            &mut s,
            "SELECT format_type(atttypid, atttypmod) FROM pg_attribute \
             WHERE attrelid = 'cc'::regclass AND attnum > 0 ORDER BY attnum"
        ),
        ["character(4)[]", "character varying(3)[]"]
    );
    child.kill().unwrap();
    child.wait().unwrap();
}
