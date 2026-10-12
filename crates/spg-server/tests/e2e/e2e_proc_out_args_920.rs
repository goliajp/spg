//! 9.2.0 — `pg_proc` for a function with OUT and INOUT parameters, as
//! PostgreSQL 18.6 lists it: `pronargs` and `proargtypes` count the input
//! parameters only, `proallargtypes` and `proargmodes` list every one
//! (NULL when all are IN), `proargnames` names each with `""` for one
//! without, and `pg_get_function_arguments` prints the mode. The function
//! is found by its input types (`'u8(int)'::regprocedure`, COMMENT, DROP).
//! SPG counted the OUT ones as inputs and named them `OUT`.

use crate::e2e_drop_column_920::{one, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn out_parameters_in_pg_proc() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE FUNCTION u7(OUT o int) LANGUAGE plpgsql AS $$ BEGIN o := 1; END $$",
        "CREATE FUNCTION u8(a int, OUT o int, OUT p text) LANGUAGE plpgsql AS $$ \
         BEGIN o := a + 1; p := 2.5; END $$",
        "CREATE FUNCTION u9(INOUT x int) LANGUAGE plpgsql AS $$ BEGIN x := x * 10; END $$",
        "CREATE FUNCTION u20(int, OUT o int) LANGUAGE plpgsql AS $$ BEGIN o := $1; END $$",
        "CREATE FUNCTION u21(a int, text) RETURNS int LANGUAGE sql AS 'SELECT a'",
        "CREATE FUNCTION u23(a int, b text) RETURNS int LANGUAGE sql AS 'SELECT a'",
        "CREATE FUNCTION u24(double precision, OUT o double precision) LANGUAGE plpgsql AS $$ \
         BEGIN o := $1; END $$",
    ] {
        ok(&mut s, sql);
    }
    // concat_ws leaves a NULL column out
    let cols = "pronargs, proargtypes::text, proallargtypes::text, proargmodes::text, \
                proargnames::text, pg_get_function_arguments(oid)";
    for (name, want) in [
        ("u7", "0||{23}|{o}|{o}|OUT o integer"),
        (
            "u8",
            "1|23|{23,23,25}|{i,o,o}|{a,o,p}|a integer, OUT o integer, OUT p text",
        ),
        ("u9", "1|23|{23}|{b}|{x}|INOUT x integer"),
        ("u20", "1|23|{23,23}|{i,o}|{\"\",o}|integer, OUT o integer"),
        ("u21", "2|23 25|{a,\"\"}|a integer, text"),
        ("u23", "2|23 25|{a,b}|a integer, b text"),
        (
            "u24",
            "1|701|{701,701}|{i,o}|{\"\",o}|double precision, OUT o double precision",
        ),
    ] {
        let sql = format!("SELECT concat_ws('|', {cols}) FROM pg_proc WHERE proname = '{name}'");
        assert_eq!(one(&mut s, &sql), want, "{name}");
    }
    assert_eq!(
        one(
            &mut s,
            "SELECT 'u8(int)'::regprocedure::text || ' ' || 'u24(double precision)'::regprocedure::text"
        ),
        "u8(integer) u24(double precision)"
    );
    ok(
        &mut s,
        "COMMENT ON FUNCTION u8(int, OUT int, OUT text) IS 'c8'",
    );
    assert_eq!(
        one(
            &mut s,
            "SELECT obj_description('u8(int)'::regprocedure, 'pg_proc')"
        ),
        "c8"
    );
    ok(&mut s, "DROP FUNCTION u24(double precision)");
    ok(&mut s, "DROP FUNCTION u8(int, OUT int, OUT text)");
    assert_eq!(
        one(
            &mut s,
            "SELECT count(*) FROM pg_proc WHERE proname IN ('u8', 'u24')"
        ),
        "0"
    );
    child.kill().unwrap();
    child.wait().unwrap();
}
