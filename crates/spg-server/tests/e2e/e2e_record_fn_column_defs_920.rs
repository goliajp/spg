//! 9.2.0 — a function returning `record` in FROM takes the column
//! definition list that names and types its columns, `f() AS (a int, b
//! text)` or `AS x(a int, b text)`, as on PostgreSQL 18.6: the list is
//! required for such a function and refused for any other, and a row whose
//! columns do not fit it is refused. SPG refused the list as a syntax
//! error and read the function's rows without one.

use crate::e2e_copy_903::{ok, rows};
use crate::e2e_drop_column_920::start;
use crate::e2e_error_position_900::{field, query};
use crate::e2e_table_locks_920::unique_dir;

#[test]
fn a_record_function_is_read_through_its_column_list() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE TABLE t (a int, b text)",
        "INSERT INTO t VALUES (1, 'x'), (2, 'y')",
        "CREATE FUNCTION s3() RETURNS SETOF record LANGUAGE plpgsql AS $$ DECLARE r record; \
         BEGIN FOR r IN SELECT * FROM t ORDER BY a LOOP RETURN NEXT r; END LOOP; END $$",
        "CREATE FUNCTION r1() RETURNS record LANGUAGE plpgsql AS $$ DECLARE r record; \
         BEGIN SELECT * INTO r FROM t WHERE a = 2; RETURN r; END $$",
        "CREATE FUNCTION f1() RETURNS SETOF int LANGUAGE sql AS 'SELECT 1'",
        "CREATE TABLE tv (a int, b varchar(5))",
        "INSERT INTO tv VALUES (1, 'p')",
        "CREATE FUNCTION sv() RETURNS SETOF record LANGUAGE plpgsql AS $$ DECLARE r record; \
         BEGIN FOR r IN SELECT * FROM tv LOOP RETURN NEXT r; END LOOP; END $$",
    ] {
        ok(&mut s, sql);
    }
    for (sql, want) in [
        ("SELECT * FROM s3() AS (a int, b text)", "1|x\n2|y\n"),
        (
            "SELECT x.b FROM s3() AS x(a int, b text) WHERE x.a = 2",
            "y\n",
        ),
        ("SELECT * FROM r1() AS (p int, q text)", "2|y\n"),
        ("SELECT q FROM r1() AS (p int, q text)", "y\n"),
        ("SELECT * FROM sv() AS (a int, b varchar)", "1|p\n"),
        (
            "SELECT * FROM json_to_record('{\"a\": 3}') AS (a int)",
            "3\n",
        ),
        (
            "SELECT * FROM jsonb_to_record('{\"a\": 1, \"b\": \"z\"}') AS x(a int, b text)",
            "1|z\n",
        ),
    ] {
        assert_eq!(rows(&mut s, sql), want, "{sql}");
    }
    let wrong = |detail: &str| format!("wrong record type supplied in RETURN NEXT|{detail}");
    let next = "PL/pgSQL function s3() line 1 at RETURN NEXT";
    for (sql, code, message, p, context) in [
        (
            "SELECT * FROM s3()",
            "42601",
            String::from("a column definition list is required for functions returning \"record\""),
            Some("15"),
            None,
        ),
        (
            "SELECT * FROM generate_series(1, 2) AS g(n int)",
            "42601",
            String::from(
                "a column definition list is only allowed for functions returning \"record\"",
            ),
            Some("42"),
            None,
        ),
        (
            "SELECT * FROM f1() AS g(x int)",
            "42601",
            String::from(
                "a column definition list is only allowed for functions returning \"record\"",
            ),
            Some("25"),
            None,
        ),
        (
            "SELECT * FROM s3() AS (a int)",
            "42804",
            wrong("Number of returned columns (2) does not match expected column count (1)."),
            None,
            Some(next),
        ),
        (
            "SELECT * FROM s3() AS (a text, b text)",
            "42804",
            wrong(
                "Returned type integer does not match expected type text in column \"a\" \
                 (position 1).",
            ),
            None,
            Some(next),
        ),
        (
            "SELECT * FROM s3() AS (a int, b int)",
            "42804",
            wrong(
                "Returned type text does not match expected type integer in column \"b\" \
                 (position 2).",
            ),
            None,
            Some(next),
        ),
    ] {
        let msgs = query(&mut s, sql);
        let e = msgs.iter().find(|m| m.ty == b'E').expect(sql);
        assert_eq!(field(&e.body, b'C').as_deref(), Some(code), "{sql}");
        let said = match field(&e.body, b'D') {
            Some(d) => format!("{}|{d}", field(&e.body, b'M').unwrap()),
            None => field(&e.body, b'M').unwrap(),
        };
        assert_eq!(said, message, "{sql}");
        assert_eq!(field(&e.body, b'P').as_deref(), p, "{sql}");
        assert_eq!(field(&e.body, b'W').as_deref(), context, "{sql}");
    }
    child.kill().unwrap();
    child.wait().unwrap();
}
