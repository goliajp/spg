//! 9.2.0 — an integer argument reaches a user function's body as the type
//! its parameter declares.
//!
//! An integer literal or column handed to a `numeric`, `real`, `double
//! precision` or `bigint` parameter stayed an integer inside the body, so
//! `x / 2` divided as integers (`h(1)` answered 0) and `x + 2147483647`
//! overflowed int4, in PL/pgSQL and SQL bodies alike, and `pg_typeof(x)`
//! said integer. Expected values are PostgreSQL 18.6's.

use crate::e2e_drop_column_920::{err, one, start};
use crate::e2e_table_locks_920::{ok, unique_dir};
use std::net::TcpStream;

fn check(s: &mut TcpStream, cases: &[(&str, &str)]) {
    for (sql, want) in cases {
        assert_eq!(one(s, sql), *want, "{sql}");
    }
}

fn create_all(s: &mut TcpStream, ddl: &[&str]) {
    for sql in ddl {
        ok(s, sql);
    }
}

#[test]
fn plpgsql_parameters_take_their_declared_type() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    create_all(
        &mut s,
        &[
            "CREATE FUNCTION p_half(x numeric) RETURNS text LANGUAGE plpgsql \
             AS $$ BEGIN RETURN (x / 2)::text; END $$",
            "CREATE FUNCTION p_big(x bigint) RETURNS bigint LANGUAGE plpgsql \
             AS $$ BEGIN RETURN x + 2147483647; END $$",
            "CREATE FUNCTION p_ty(x bigint) RETURNS text LANGUAGE plpgsql \
             AS $$ BEGIN RETURN pg_typeof(x)::text; END $$",
            "CREATE FUNCTION p_assign(x bigint) RETURNS text LANGUAGE plpgsql \
             AS $$ DECLARE t text; BEGIN t := pg_typeof(x)::text; RETURN t; END $$",
            "CREATE FUNCTION p_into(x bigint) RETURNS text LANGUAGE plpgsql \
             AS $$ DECLARE t text; BEGIN SELECT pg_typeof(x)::text INTO t; RETURN t; END $$",
            "CREATE FUNCTION p_three(x smallint, y numeric, z real) RETURNS text \
             LANGUAGE plpgsql AS $$ BEGIN RETURN pg_typeof(x)::text || ',' || \
             pg_typeof(y)::text || ',' || pg_typeof(z)::text; END $$",
            "CREATE FUNCTION p_real(x real) RETURNS text LANGUAGE plpgsql \
             AS $$ BEGIN RETURN (x / 3)::text; END $$",
            "CREATE FUNCTION p_f8(x double precision) RETURNS text LANGUAGE plpgsql \
             AS $$ BEGIN RETURN pg_typeof(x)::text || ':' || (x / 3)::text; END $$",
        ],
    );
    check(
        &mut s,
        &[
            ("SELECT p_half(1)", "0.50000000000000000000"),
            ("SELECT p_big(1)", "2147483648"),
            ("SELECT p_big('1')", "2147483648"),
            ("SELECT p_ty(1)", "bigint"),
            ("SELECT p_assign(1)", "bigint"),
            ("SELECT p_into(1)", "bigint"),
            ("SELECT p_three(1::smallint, 2, 3)", "smallint,numeric,real"),
            ("SELECT p_real(1)", "0.3333333333333333"),
            ("SELECT p_f8(1)", "double precision:0.3333333333333333"),
        ],
    );
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn sql_parameters_take_their_declared_type() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    create_all(
        &mut s,
        &[
            "CREATE FUNCTION s_half(x numeric) RETURNS numeric LANGUAGE sql AS $$ SELECT x / 2 $$",
            "CREATE FUNCTION s_big(x bigint) RETURNS bigint LANGUAGE sql \
             AS $$ SELECT x + 2147483647 $$",
            "CREATE FUNCTION s_ty(x bigint) RETURNS text LANGUAGE sql \
             AS $$ SELECT pg_typeof(x)::text $$",
            "CREATE FUNCTION s_real(x real) RETURNS text LANGUAGE sql \
             AS $$ SELECT pg_typeof(x)::text || ':' || (x / 3)::text $$",
            "CREATE FUNCTION s_two(x numeric, y int) RETURNS text LANGUAGE sql \
             AS $$ SELECT pg_typeof(x)::text || ',' || pg_typeof(y)::text || ',' || (x / 3)::text $$",
            "CREATE TABLE s_t(i int, s smallint)",
            "INSERT INTO s_t VALUES (1, 3), (2, 5)",
        ],
    );
    check(
        &mut s,
        &[
            ("SELECT s_half(1)", "0.50000000000000000000"),
            ("SELECT s_half(3::int)", "1.5000000000000000"),
            ("SELECT s_big(1)", "2147483648"),
            ("SELECT s_ty(1)", "bigint"),
            ("SELECT s_real(1)", "real:0.3333333333333333"),
            (
                "SELECT s_two(1, 2)",
                "numeric,integer,0.33333333333333333333",
            ),
            (
                "SELECT s_two(1.5, 2)",
                "numeric,integer,0.50000000000000000000",
            ),
            (
                "SELECT s_half(s) FROM s_t ORDER BY s",
                "1.5000000000000000,2.5000000000000000",
            ),
        ],
    );
    ok(&mut s, "PREPARE s_p(int) AS SELECT s_half($1)");
    check(&mut s, &[("EXECUTE s_p(5)", "2.5000000000000000")]);
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn every_call_form_binds_by_the_declared_type() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    create_all(
        &mut s,
        &[
            "CREATE FUNCTION f_ov(x bigint) RETURNS text LANGUAGE plpgsql \
             AS $$ BEGIN RETURN 'big:' || pg_typeof(x)::text; END $$",
            "CREATE FUNCTION f_ov(x text) RETURNS text LANGUAGE plpgsql \
             AS $$ BEGIN RETURN 'text:' || pg_typeof(x)::text; END $$",
            "CREATE FUNCTION f_def(x int, y numeric DEFAULT 1) RETURNS text LANGUAGE plpgsql \
             AS $$ BEGIN RETURN pg_typeof(y)::text || ':' || (y / 4)::text; END $$",
            "CREATE FUNCTION f_def2(x bigint DEFAULT 2147483647) RETURNS bigint \
             LANGUAGE sql AS $$ SELECT x + 1 $$",
            "CREATE FUNCTION f_var(VARIADIC xs numeric[]) RETURNS text LANGUAGE plpgsql \
             AS $$ BEGIN RETURN pg_typeof(xs)::text || ':' || (xs[1] / 2)::text; END $$",
            "CREATE FUNCTION f_var2(VARIADIC xs bigint[]) RETURNS bigint LANGUAGE sql \
             AS $$ SELECT xs[1] + 2147483647 $$",
            "CREATE DOMAIN f_dnum AS numeric CHECK (VALUE >= 0)",
            "CREATE FUNCTION f_dom(x f_dnum) RETURNS text LANGUAGE plpgsql \
             AS $$ BEGIN RETURN pg_typeof(x)::text || ':' || (x / 2)::text; END $$",
            "CREATE DOMAIN f_dbig AS bigint",
            "CREATE FUNCTION f_dom2(x f_dbig) RETURNS bigint LANGUAGE sql \
             AS $$ SELECT x + 2147483647 $$",
            "CREATE FUNCTION f_out(x numeric, OUT y text, OUT z text) LANGUAGE plpgsql \
             AS $$ BEGIN y := pg_typeof(x)::text; z := (x / 2)::text; END $$",
            "CREATE FUNCTION f_inout(INOUT x numeric) LANGUAGE plpgsql \
             AS $$ BEGIN x := x / 2; END $$",
            "CREATE TABLE f_log(v text)",
            "CREATE PROCEDURE f_proc(x numeric) LANGUAGE plpgsql AS $$ BEGIN \
             INSERT INTO f_log VALUES (pg_typeof(x)::text || ':' || (x / 2)::text); END $$",
            "CREATE PROCEDURE f_proc2(x bigint) LANGUAGE sql \
             AS $$ INSERT INTO f_log VALUES ((x + 2147483647)::text) $$",
            "CREATE PROCEDURE f_proc3(INOUT x numeric) LANGUAGE plpgsql \
             AS $$ BEGIN x := x / 2; END $$",
            "CREATE FUNCTION f_vf(x numeric) RETURNS numeric LANGUAGE sql IMMUTABLE \
             AS $$ SELECT x / 2 $$",
            "CREATE VIEW f_v AS SELECT f_vf(1) AS a, f_ov(1) AS b",
            "CREATE TABLE f_t(i int)",
            "INSERT INTO f_t VALUES (1), (2)",
            "CREATE INDEX f_ti ON f_t (f_vf(i))",
        ],
    );
    ok(&mut s, "CALL f_proc(1)");
    ok(&mut s, "CALL f_proc2(1)");
    check(
        &mut s,
        &[
            ("SELECT f_ov(1)", "big:bigint"),
            ("SELECT f_ov('a')", "text:text"),
            ("SELECT f_def(1)", "numeric:0.25000000000000000000"),
            ("SELECT f_def(1, 2)", "numeric:0.50000000000000000000"),
            (
                "SELECT f_def(y => 3, x => 1)",
                "numeric:0.75000000000000000000",
            ),
            ("SELECT f_def2()", "2147483648"),
            ("SELECT f_var(1, 2)", "numeric[]:0.50000000000000000000"),
            ("SELECT f_var2(1, 2)", "2147483648"),
            ("SELECT f_dom(1)", "f_dnum:0.50000000000000000000"),
            ("SELECT f_dom2(1)", "2147483648"),
            ("SELECT * FROM f_out(1)", "numeric|0.50000000000000000000"),
            ("SELECT f_inout(1)", "0.50000000000000000000"),
            ("CALL f_proc3(1)", "0.50000000000000000000"),
            (
                "SELECT v FROM f_log ORDER BY v",
                "2147483648,numeric:0.50000000000000000000",
            ),
            ("SELECT * FROM f_v", "0.50000000000000000000|big:bigint"),
            (
                "SELECT i, f_vf(i) FROM f_t ORDER BY i",
                "1|0.50000000000000000000,2|1.00000000000000000000",
            ),
            ("SELECT i FROM f_t WHERE f_vf(i) = 0.5", "1"),
        ],
    );
    let refused = err(&mut s, "SELECT f_dom(-1)");
    assert!(
        refused.contains("value for domain f_dnum violates check constraint \"f_dnum_check\""),
        "{refused}"
    );
    child.kill().unwrap();
    child.wait().unwrap();
}
