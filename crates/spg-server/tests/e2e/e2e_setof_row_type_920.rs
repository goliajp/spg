//! 9.2.0 — a function `RETURNS SETOF t`, t a table or a composite type,
//! has t's columns in FROM: `SELECT * FROM f()` gives `1|x`, and a column
//! of t can be named and filtered on. SPG gave one column, the first of a
//! SQL function's rows and, for a PL/pgSQL `RETURN NEXT r`, the row as
//! text. Expected values are PostgreSQL 18.6's.

use crate::e2e_copy_903::{ok, rows};
use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::unique_dir;

#[test]
fn a_set_of_a_row_type_has_its_columns() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    let loop_over = |var: &str| {
        format!(
            "DECLARE r {var}; BEGIN FOR r IN SELECT * FROM t ORDER BY a LOOP RETURN NEXT r; END LOOP; END"
        )
    };
    for sql in [
        String::from("CREATE TABLE t (a int, b text)"),
        String::from("INSERT INTO t VALUES (1, 'x'), (2, 'y')"),
        String::from("CREATE TYPE pr AS (p int, q text)"),
        format!(
            "CREATE FUNCTION s1() RETURNS SETOF t LANGUAGE plpgsql AS $$ {} $$",
            loop_over("t")
        ),
        format!(
            "CREATE FUNCTION s2() RETURNS SETOF t LANGUAGE plpgsql AS $$ {} $$",
            loop_over("record")
        ),
        String::from(
            "CREATE FUNCTION s5() RETURNS SETOF pr LANGUAGE plpgsql AS $$ \
             BEGIN RETURN NEXT ROW(7, 'z')::pr; RETURN NEXT ROW(8, 'w')::pr; END $$",
        ),
        String::from(
            "CREATE FUNCTION s7() RETURNS SETOF t LANGUAGE plpgsql AS $$ BEGIN RETURN; END $$",
        ),
        String::from(
            "CREATE FUNCTION q1() RETURNS SETOF t LANGUAGE sql AS 'SELECT * FROM t ORDER BY a'",
        ),
    ] {
        ok(&mut s, &sql);
    }
    for (sql, want) in [
        ("SELECT * FROM s1()", "1|x\n2|y\n"),
        ("SELECT b, a FROM s1() WHERE a = 2", "y|2\n"),
        ("SELECT s1()", "(1,x)\n(2,y)\n"),
        ("SELECT (s1()).b", "x\ny\n"),
        ("SELECT * FROM s2()", "1|x\n2|y\n"),
        ("SELECT * FROM s5()", "7|z\n8|w\n"),
        ("SELECT q FROM s5() ORDER BY p DESC", "w\nz\n"),
        ("SELECT * FROM s7()", ""),
        ("SELECT count(*) FROM s7()", "0\n"),
        ("SELECT * FROM q1()", "1|x\n2|y\n"),
        ("SELECT b FROM q1() WHERE a = 1", "x\n"),
        ("SELECT q1()", "(1,x)\n(2,y)\n"),
    ] {
        assert_eq!(rows(&mut s, sql), want, "{sql}");
    }
    child.kill().unwrap();
    child.wait().unwrap();
}
