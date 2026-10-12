//! 9.2.0 — a value stored in a PL/pgSQL variable is converted to the
//! variable's declared type, by `:=`, `SELECT … INTO`, a FOR loop and a
//! function's argument alike, and held to a varchar(n) / char(n) length,
//! as in PostgreSQL 18.6. SPG kept the value as computed: `x int := 2.6`
//! held 2.6, and `varchar(2) := 'abc'` was accepted.

use crate::e2e_drop_column_920::{one, start};
use crate::e2e_error_position_900::{field, query};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn an_assignment_takes_the_declared_type() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    ok(
        &mut s,
        "CREATE FUNCTION pa(a int) RETURNS int LANGUAGE plpgsql AS $$ BEGIN a := 2.6; RETURN a; END $$",
    );
    assert_eq!(one(&mut s, "SELECT pa(1)"), "3");
    ok(
        &mut s,
        "CREATE FUNCTION pc(a int) RETURNS text LANGUAGE plpgsql AS $$ BEGIN a := 2.6; RETURN a; END $$",
    );
    assert_eq!(one(&mut s, "SELECT pc(1)"), "3");
    for (body, want) in [
        (
            "DECLARE x int; BEGIN x := 2.6; RAISE NOTICE '%', x; END",
            "3",
        ),
        (
            "DECLARE x int; BEGIN x := '7'; RAISE NOTICE '%', x + 1; END",
            "8",
        ),
        (
            "DECLARE x boolean; BEGIN x := 'yes'; RAISE NOTICE '%', x; END",
            "t",
        ),
        (
            "DECLARE x date; BEGIN x := '2026-01-02'; RAISE NOTICE '%', x + 1; END",
            "2026-01-03",
        ),
        (
            "DECLARE x numeric(5,1); BEGIN x := 2.66; RAISE NOTICE '%', x; END",
            "2.7",
        ),
        (
            "DECLARE x char(4); BEGIN x := 'ab'; RAISE NOTICE '[%]', x; END",
            "[ab  ]",
        ),
        (
            "DECLARE x varchar(3); BEGIN x := 'ab   '; RAISE NOTICE '[%]', x; END",
            "[ab ]",
        ),
        (
            "DECLARE x int; BEGIN SELECT 2.6 INTO x; RAISE NOTICE '%', x; END",
            "3",
        ),
        (
            "DECLARE x int; BEGIN FOR x IN SELECT 2.6 LOOP RAISE NOTICE '%', x; END LOOP; END",
            "3",
        ),
        (
            "DECLARE x int; BEGIN BEGIN DECLARE x text; BEGIN x := 2.6; END; END; \
             x := 2.6; RAISE NOTICE '%', x; END",
            "3",
        ),
    ] {
        let sql = format!("DO $$ {body} $$");
        let msgs = query(&mut s, &sql);
        assert!(msgs.iter().all(|m| m.ty != b'E'), "{sql}");
        let notes: Vec<String> = msgs
            .iter()
            .filter(|m| m.ty == b'N')
            .filter_map(|m| field(&m.body, b'M'))
            .collect();
        assert_eq!(notes, [want], "{sql}");
    }
    for (body, code, msg) in [
        (
            "DECLARE x varchar(2); BEGIN x := 'abc'; END",
            "22001",
            "value too long for type character varying(2)",
        ),
        (
            "DECLARE x char(2); BEGIN x := 'abc'; END",
            "22001",
            "value too long for type character(2)",
        ),
        (
            "DECLARE x int; BEGIN x := 'abc'; END",
            "22P02",
            "invalid input syntax for type integer: \"abc\"",
        ),
    ] {
        let sql = format!("DO $$ {body} $$");
        let msgs = query(&mut s, &sql);
        let e = msgs.iter().find(|m| m.ty == b'E').expect(&sql);
        assert_eq!(field(&e.body, b'C').as_deref(), Some(code), "{sql}");
        assert_eq!(field(&e.body, b'M').as_deref(), Some(msg), "{sql}");
    }
    child.kill().unwrap();
    child.wait().unwrap();
}
