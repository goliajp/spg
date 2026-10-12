//! 9.2.0 — a function returns a row, as on PostgreSQL 18.6: a SQL body
//! that selects several values answers the row of its OUT parameters or
//! of the composite type it returns, and a PL/pgSQL variable of a
//! composite type holds a row its fields and whole assignments keep in
//! step. SPG refused the SQL body (`must select exactly one value`) and
//! answered NULL for the PL/pgSQL one.

use crate::e2e_copy_903::{ok, rows};
use crate::e2e_drop_column_920::start;
use crate::e2e_error_position_900::{field, query};
use crate::e2e_table_locks_920::unique_dir;

const SETUP: &[&str] = &[
    "CREATE TYPE pr AS (k int, v text)",
    "CREATE FUNCTION s1(OUT a int, OUT b text) AS 'SELECT 1, ''x''' LANGUAGE sql",
    "CREATE FUNCTION mk(n int) RETURNS pr LANGUAGE sql AS 'SELECT n, ''v'' || n'",
    "CREATE FUNCTION mkp(n int) RETURNS pr LANGUAGE plpgsql AS \
     $$ DECLARE r pr; BEGIN r.k := n; r.v := 'p'; RETURN r; END $$",
    "CREATE FUNCTION m2(n int) RETURNS pr LANGUAGE plpgsql AS \
     $$ DECLARE r pr; BEGIN r := ROW(n, 'b'); RETURN r; END $$",
    "CREATE FUNCTION m3(n int) RETURNS pr LANGUAGE plpgsql AS \
     $$ DECLARE r pr; BEGIN r.k := n; RETURN r; END $$",
    "CREATE FUNCTION m6(n int) RETURNS pr LANGUAGE plpgsql AS \
     $$ DECLARE r pr; BEGIN SELECT n, 'c' INTO r; RETURN r; END $$",
    "CREATE FUNCTION n1() RETURNS pr LANGUAGE plpgsql AS $$ DECLARE r pr; BEGIN RETURN r; END $$",
    "CREATE FUNCTION n2() RETURNS text LANGUAGE plpgsql AS \
     $$ DECLARE r pr; BEGIN r := ROW(1, 'a', 3); RETURN r::text; END $$",
    "CREATE FUNCTION n3() RETURNS text LANGUAGE plpgsql AS \
     $$ DECLARE r pr; BEGIN r := ROW(1); RETURN r::text; END $$",
    "CREATE FUNCTION n4() RETURNS text LANGUAGE plpgsql AS $$ DECLARE r pr; \
     BEGIN r.k := '7'; r := NULL; RETURN coalesce(r::text, 'none') || coalesce(r.k::text, 'null'); END $$",
    "CREATE FUNCTION n5() RETURNS text LANGUAGE plpgsql AS \
     $$ DECLARE r pr; BEGIN SELECT 9 INTO r; RETURN r::text; END $$",
    "CREATE FUNCTION n7() RETURNS text LANGUAGE plpgsql AS \
     $$ DECLARE r pr := ROW(3, 'd'); BEGIN RETURN r.v || r.k; END $$",
    "CREATE FUNCTION n8() RETURNS text LANGUAGE plpgsql AS $$ DECLARE r pr; BEGIN \
     FOR r IN SELECT g, 'w' || g FROM generate_series(1, 2) g LOOP END LOOP; RETURN r::text; END $$",
];

#[test]
fn a_function_returns_a_row() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in SETUP {
        ok(&mut s, sql);
    }
    for (sql, want) in [
        ("SELECT s1()", "(1,x)\n"),
        ("SELECT * FROM s1()", "1|x\n"),
        ("SELECT (s1()).b", "x\n"),
        ("SELECT mk(2)", "(2,v2)\n"),
        ("SELECT * FROM mk(3)", "3|v3\n"),
        ("SELECT (mk(4)).v", "v4\n"),
        ("SELECT x.v FROM mk(8) AS x", "v8\n"),
        ("SELECT mkp(5)", "(5,p)\n"),
        ("SELECT * FROM mkp(6)", "6|p\n"),
        ("SELECT m2(2), (m2(7)).v", "(2,b)|b\n"),
        ("SELECT m3(3)", "(3,)\n"),
        ("SELECT m6(6)", "(6,c)\n"),
        ("SELECT n1() IS NULL", "t\n"),
        ("SELECT n2(), n3()", "(1,a)|(1,)\n"),
        ("SELECT n4()", "nonenull\n"),
        ("SELECT n5(), n7(), n8()", "(9,)|d3|(2,w2)\n"),
    ] {
        assert_eq!(rows(&mut s, sql), want, "{sql}");
    }
    for (sql, msg, detail) in [
        (
            "DO $$ DECLARE r pr; BEGIN r := 5; END $$",
            "malformed record literal: \"5\"",
            Some("Missing left parenthesis."),
        ),
        (
            "DO $$ DECLARE r pr; BEGIN r := '(1,a,b)'; END $$",
            "malformed record literal: \"(1,a,b)\"",
            Some("Too many columns."),
        ),
        (
            "DO $$ DECLARE r pr; BEGIN r.k := 'x'; END $$",
            "invalid input syntax for type integer: \"x\"",
            None,
        ),
    ] {
        let msgs = query(&mut s, sql);
        let e = msgs.iter().find(|m| m.ty == b'E').expect(sql);
        assert_eq!(field(&e.body, b'C').as_deref(), Some("22P02"), "{sql}");
        assert_eq!(field(&e.body, b'M').as_deref(), Some(msg), "{sql}");
        assert_eq!(field(&e.body, b'D').as_deref(), detail, "{sql}");
    }
    child.kill().unwrap();
    child.wait().unwrap();
}
