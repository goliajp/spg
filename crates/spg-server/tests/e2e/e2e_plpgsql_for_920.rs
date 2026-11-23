//! 9.2.0 — PL/pgSQL's FOR over rows: a list of targets, any query (VALUES,
//! WITH, TABLE, a write with RETURNING), EXECUTE … USING; a target that is
//! no variable is refused, where it was taken for a record of the loop's.
//! Expected values are PostgreSQL 18.6's.

use crate::e2e_drop_column_920::{one, start};
use crate::e2e_error_position_900::refused;
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn a_loop_binds_its_targets() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    ok(&mut s, "CREATE TABLE ft (z int)");
    for (body, want) in [
        (
            "FOR a, b IN SELECT g, 'x' || g FROM generate_series(1, 2) g LOOP o := o || a || b; END LOOP; o := o || a;",
            "1x12x22",
        ),
        (
            "FOR a IN SELECT g FROM generate_series(1, 2) g LOOP o := o || a; END LOOP; o := o || a;",
            "122",
        ),
        (
            "FOR a, b IN EXECUTE 'SELECT $1, $2' USING 3, 'k' LOOP o := o || a || b; END LOOP;",
            "3k",
        ),
        (
            "FOR r IN EXECUTE 'SELECT ' || 4 || ' AS q' LOOP o := o || r.q; END LOOP;",
            "4",
        ),
        (
            "FOR a, b IN SELECT 3 LOOP o := o || a || coalesce(b, '-'); END LOOP;",
            "3-",
        ),
        (
            "FOR r IN VALUES (1), (2) LOOP o := o || r.column1; END LOOP;",
            "12",
        ),
        (
            "FOR r IN WITH x AS (SELECT 5 AS m) SELECT * FROM x LOOP o := o || r.m; END LOOP;",
            "5",
        ),
        (
            "FOR r IN TABLE pg_am LOOP o := o || r.amname; EXIT; END LOOP;",
            "heap",
        ),
        (
            "FOR r IN (SELECT 6 AS q) LOOP o := o || r.q; END LOOP;",
            "6",
        ),
        (
            "FOR a IN INSERT INTO ft VALUES (7), (8) RETURNING z LOOP o := o || a; END LOOP;",
            "78",
        ),
        (
            "FOR r IN SELECT 1 AS q LOOP o := o || blk.r.q; END LOOP;",
            "1",
        ),
        (
            "FOR a IN SELECT 1 WHERE false LOOP NULL; END LOOP; o := coalesce(a, 0) || found::text;",
            "0false",
        ),
        (
            "<<lp>> FOR i IN REVERSE 3..1 LOOP o := o || lp.i; END LOOP lp;",
            "321",
        ),
        ("FOR i IN 1..(SELECT 2) LOOP o := o || i; END LOOP;", "12"),
    ] {
        ok(&mut s, "DROP FUNCTION IF EXISTS ff()");
        ok(
            &mut s,
            &format!(
                "CREATE FUNCTION ff() RETURNS text LANGUAGE plpgsql AS $$ <<blk>> DECLARE \
                 o text := ''; a int; b text; r record; BEGIN {body} RETURN o; END $$"
            ),
        );
        assert_eq!(one(&mut s, "SELECT ff()"), want, "{body}");
    }
}

#[test]
fn what_is_no_target() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    let rows =
        "loop variable of loop over rows must be a record variable or list of scalar variables";
    for (body, code, message, at) in [
        (
            "BEGIN FOR y IN SELECT 1 LOOP NULL; END LOOP; END",
            "42601",
            rows,
            "y IN",
        ),
        (
            "BEGIN FOR y IN EXECUTE 'SELECT 1' LOOP NULL; END LOOP; END",
            "42601",
            rows,
            "y IN",
        ),
        (
            "DECLARE a int; BEGIN FOR a, nosuch IN SELECT 1, 2 LOOP NULL; END LOOP; END",
            "42601",
            "\"nosuch\" is not a known variable",
            "nosuch",
        ),
        (
            "DECLARE c CONSTANT int := 1; BEGIN FOR c IN SELECT 2 LOOP NULL; END LOOP; END",
            "22005",
            "variable \"c\" is declared CONSTANT",
            "c IN",
        ),
        (
            "DECLARE a int; b int; BEGIN FOR a, b IN 1..2 LOOP NULL; END LOOP; END",
            "42601",
            "integer FOR loop must have only one target variable",
            "a, b",
        ),
        (
            "DECLARE r record; BEGIN FOR r, r IN SELECT 1 LOOP NULL; END LOOP; END",
            "42601",
            "syntax error at or near \",\"",
            ", r",
        ),
        (
            "DECLARE a int; r record; BEGIN FOR a, r IN SELECT 1, 2 LOOP NULL; END LOOP; END",
            "42601",
            "\"r\" is not a scalar variable",
            "r IN",
        ),
    ] {
        let sql = format!("DO $$ {body} $$");
        let e = refused(&mut s, &sql);
        let position = (sql.find(at).unwrap() + 1).to_string();
        assert_eq!(
            (e.0.as_str(), e.1.as_str(), e.2),
            (code, message, Some(position)),
            "{body}"
        );
    }
}
