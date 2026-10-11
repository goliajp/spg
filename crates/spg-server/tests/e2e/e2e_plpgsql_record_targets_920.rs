//! 9.2.0 — PL/pgSQL reads and writes a record variable's fields after
//! `SELECT … INTO rec`, assigns `rec.f := …` and `$n := …`, and treats an
//! argument's name and its `$n` as one variable; FOUND after SELECT INTO
//! says whether a row came back, not whether its value was NULL. SPG
//! refused the assignments at CREATE and could not read `rec.f` after
//! SELECT INTO. Expected values are PostgreSQL 18.6's.

use crate::e2e_drop_column_920::{one, start};
use crate::e2e_error_position_900::{field, query};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn record_fields_and_positional_arguments_are_variables() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE TABLE t (a int, b text)",
        "INSERT INTO t VALUES (1, 'x'), (2, 'y')",
        "CREATE TABLE w (v int)",
        "CREATE FUNCTION rf() RETURNS text LANGUAGE plpgsql AS $$ DECLARE r t; \
         BEGIN SELECT * INTO r FROM t WHERE a = 1; r.b := 'w'; RETURN r.a || r.b; END $$",
        "CREATE FUNCTION pf(x int) RETURNS text LANGUAGE plpgsql AS $$ DECLARE s text; \
         BEGIN $1 := 2; SELECT b INTO s FROM t WHERE a = $1; RETURN s || x; END $$",
        "CREATE FUNCTION nf(x int) RETURNS text LANGUAGE plpgsql AS $$ \
         BEGIN x := 7; RETURN $1 || ',' || x; END $$",
        "CREATE FUNCTION inf(x int) RETURNS text LANGUAGE plpgsql AS $$ \
         BEGIN SELECT 8 INTO $1; RETURN x::text; END $$",
        "CREATE FUNCTION sf(x int) RETURNS text LANGUAGE plpgsql AS $$ \
         BEGIN DECLARE x int := 5; BEGIN x := 6; END; x := 3; RETURN $1 || ',' || x; END $$",
        "CREATE FUNCTION sf2(x int) RETURNS text LANGUAGE plpgsql AS $$ \
         BEGIN DECLARE x int := 5; BEGIN x := 6; END; RETURN $1 || ',' || x; END $$",
        "CREATE FUNCTION wf(x int) RETURNS int LANGUAGE plpgsql AS $$ \
         BEGIN $1 := x + 1; INSERT INTO w VALUES (x); RETURN x; END $$",
        "CREATE PROCEDURE pp(x int) LANGUAGE plpgsql AS $$ \
         BEGIN $1 := 9; RAISE NOTICE 'x=%', x; END $$",
    ] {
        ok(&mut s, sql);
    }
    for (sql, want) in [
        ("SELECT rf()", "1w"),
        ("SELECT pf(1)", "y2"),
        ("SELECT nf(1)", "7,7"),
        ("SELECT inf(1)", "8"),
        ("SELECT sf(1)", "3,3"),
        ("SELECT sf2(1)", "1,1"),
        ("SELECT wf(4)", "5"),
        ("SELECT v FROM w", "5"),
    ] {
        assert_eq!(one(&mut s, sql), want, "{sql}");
    }
    for (sql, want) in [
        (
            "DO $$ DECLARE r record; BEGIN SELECT 5 AS f, 'z' AS g INTO r; \
             RAISE NOTICE 'f=% g=%', r.f, r.g; END $$",
            vec!["f=5 g=z"],
        ),
        (
            "DO $$ DECLARE x int; BEGIN SELECT NULL::int INTO x; RAISE NOTICE '%', FOUND; END $$",
            vec!["t"],
        ),
        (
            "DO $$ DECLARE r record; BEGIN SELECT a, b INTO r FROM t WHERE a = 9; \
             RAISE NOTICE '% %', FOUND, r.a; END $$",
            vec!["f <NULL>"],
        ),
        (
            "DO $$ DECLARE r record; BEGIN FOR r IN SELECT a, b FROM t ORDER BY a LOOP \
             r.b := r.b || '!'; RAISE NOTICE '%', r.b; END LOOP; END $$",
            vec!["x!", "y!"],
        ),
        ("CALL pp(1)", vec!["x=9"]),
    ] {
        let msgs = query(&mut s, sql);
        assert!(msgs.iter().all(|m| m.ty != b'E'), "{sql}");
        let got: Vec<String> = msgs
            .iter()
            .filter(|m| m.ty == b'N')
            .filter_map(|m| field(&m.body, b'M'))
            .collect();
        assert_eq!(got, want, "{sql}");
    }
    // the second SELECT INTO leaves no field of the first row behind
    let msgs = query(
        &mut s,
        "DO $$ DECLARE r record; BEGIN SELECT 1 AS p, 2 AS q INTO r; \
         SELECT 3 AS p INTO r; RAISE NOTICE '%', r.q; END $$",
    );
    assert!(msgs.iter().any(|m| m.ty == b'E'));
    child.kill().unwrap();
    child.wait().unwrap();
}
