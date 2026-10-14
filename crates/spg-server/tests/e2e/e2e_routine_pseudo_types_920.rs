//! 9.2.0 — the pseudo-types a routine's signature may name, as PostgreSQL
//! 18.6 decides when it makes one: an `internal` result (RETURNS, SETOF,
//! TABLE or OUT) needs an `internal` input, a polymorphic result an input
//! of its family, and the language then takes only the pseudo-types it
//! can pass. An array of a pseudo-type other than record or cstring does
//! not exist. SPG made every such routine.

use crate::e2e_drop_column_920::start;
use crate::e2e_error_position_900::refused;
use crate::e2e_table_locks_920::{err_detail, ok, unique_dir};

#[test]
fn a_routine_names_only_the_pseudo_types_its_language_takes() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for (sql, code, message) in [
        (
            "CREATE FUNCTION f1(internal) RETURNS int LANGUAGE sql AS $$ SELECT 1 $$",
            "42P13",
            "SQL functions cannot have arguments of type internal",
        ),
        (
            "CREATE FUNCTION f2(int) RETURNS internal LANGUAGE sql AS $$ SELECT 1 $$",
            "42P13",
            "unsafe use of pseudo-type \"internal\"",
        ),
        (
            "CREATE FUNCTION f3(internal, int) RETURNS int LANGUAGE plpgsql AS $$ BEGIN RETURN 1; END $$",
            "0A000",
            "PL/pgSQL functions cannot accept type internal",
        ),
        (
            "CREATE FUNCTION f4(int) RETURNS internal LANGUAGE plpgsql AS $$ BEGIN RETURN 1; END $$",
            "42P13",
            "unsafe use of pseudo-type \"internal\"",
        ),
        (
            "CREATE FUNCTION f5(cstring) RETURNS int LANGUAGE sql AS $$ SELECT 1 $$",
            "42P13",
            "SQL functions cannot have arguments of type cstring",
        ),
        (
            "CREATE FUNCTION f6(int) RETURNS cstring LANGUAGE sql AS $$ SELECT 'a' $$",
            "42P13",
            "SQL functions cannot return type cstring",
        ),
        (
            "CREATE FUNCTION f7(language_handler) RETURNS int LANGUAGE sql AS $$ SELECT 1 $$",
            "42P13",
            "SQL functions cannot have arguments of type language_handler",
        ),
        (
            "CREATE FUNCTION f8(int) RETURNS language_handler LANGUAGE sql AS $$ SELECT 1 $$",
            "42P13",
            "SQL functions cannot return type language_handler",
        ),
        (
            "CREATE FUNCTION f9(int) RETURNS fdw_handler LANGUAGE sql AS $$ SELECT 1 $$",
            "42P13",
            "SQL functions cannot return type fdw_handler",
        ),
        (
            "CREATE FUNCTION f10(int) RETURNS index_am_handler LANGUAGE sql AS $$ SELECT 1 $$",
            "42P13",
            "SQL functions cannot return type index_am_handler",
        ),
        (
            "CREATE FUNCTION f11(int) RETURNS tsm_handler LANGUAGE sql AS $$ SELECT 1 $$",
            "42P13",
            "SQL functions cannot return type tsm_handler",
        ),
        (
            "CREATE FUNCTION f12(int) RETURNS table_am_handler LANGUAGE sql AS $$ SELECT 1 $$",
            "42P13",
            "SQL functions cannot return type table_am_handler",
        ),
        (
            "CREATE PROCEDURE p1(internal) LANGUAGE sql AS $$ SELECT 1 $$",
            "42P13",
            "SQL functions cannot have arguments of type internal",
        ),
        (
            "CREATE FUNCTION f13(OUT x internal) LANGUAGE sql AS $$ SELECT 1 $$",
            "42P13",
            "unsafe use of pseudo-type \"internal\"",
        ),
        (
            "CREATE FUNCTION f14(VARIADIC internal[]) RETURNS int LANGUAGE sql AS $$ SELECT 1 $$",
            "42704",
            "type internal[] does not exist",
        ),
        (
            "CREATE FUNCTION f15(int) RETURNS SETOF internal LANGUAGE sql AS $$ SELECT 1 $$",
            "42P13",
            "unsafe use of pseudo-type \"internal\"",
        ),
        (
            "CREATE FUNCTION f16(int) RETURNS anyelement LANGUAGE sql AS $$ SELECT 1 $$",
            "42P13",
            "cannot determine result data type",
        ),
        (
            "CREATE FUNCTION f17(int) RETURNS TABLE (x internal) LANGUAGE sql AS $$ SELECT 1 $$",
            "42P13",
            "unsafe use of pseudo-type \"internal\"",
        ),
        (
            "CREATE FUNCTION a1(record) RETURNS int LANGUAGE sql AS $$ SELECT 1 $$",
            "42P13",
            "SQL functions cannot have arguments of type record",
        ),
        (
            "CREATE FUNCTION a2(void) RETURNS int LANGUAGE sql AS $$ SELECT 1 $$",
            "42P13",
            "SQL functions cannot have arguments of type void",
        ),
        (
            "CREATE FUNCTION a3(\"any\") RETURNS int LANGUAGE sql AS $$ SELECT 1 $$",
            "42P13",
            "SQL functions cannot have arguments of type \"any\"",
        ),
        (
            "CREATE FUNCTION a5(pg_ddl_command) RETURNS int LANGUAGE sql AS $$ SELECT 1 $$",
            "42P13",
            "SQL functions cannot have arguments of type pg_ddl_command",
        ),
        (
            "CREATE FUNCTION a6(trigger) RETURNS int LANGUAGE sql AS $$ SELECT 1 $$",
            "42P13",
            "SQL functions cannot have arguments of type trigger",
        ),
        (
            "CREATE FUNCTION a8(unknown) RETURNS int LANGUAGE sql AS $$ SELECT 1 $$",
            "42P13",
            "SQL functions cannot have arguments of type unknown",
        ),
        (
            "CREATE FUNCTION r2(int) RETURNS \"any\" LANGUAGE sql AS $$ SELECT 1 $$",
            "42P13",
            "SQL functions cannot return type \"any\"",
        ),
        (
            "CREATE FUNCTION r3(int) RETURNS pg_ddl_command LANGUAGE sql AS $$ SELECT 1 $$",
            "42P13",
            "SQL functions cannot return type pg_ddl_command",
        ),
        (
            "CREATE FUNCTION r4(int) RETURNS unknown LANGUAGE sql AS $$ SELECT 'a' $$",
            "42P13",
            "SQL functions cannot return type unknown",
        ),
        (
            "CREATE FUNCTION p2(cstring) RETURNS int LANGUAGE plpgsql AS $$ BEGIN RETURN 1; END $$",
            "0A000",
            "PL/pgSQL functions cannot accept type cstring",
        ),
        (
            "CREATE FUNCTION p3(\"any\") RETURNS int LANGUAGE plpgsql AS $$ BEGIN RETURN 1; END $$",
            "0A000",
            "PL/pgSQL functions cannot accept type \"any\"",
        ),
        (
            "CREATE FUNCTION p4(int) RETURNS cstring LANGUAGE plpgsql AS $$ BEGIN RETURN 'a'; END $$",
            "0A000",
            "PL/pgSQL functions cannot return type cstring",
        ),
        (
            "CREATE FUNCTION p5(int) RETURNS \"any\" LANGUAGE plpgsql AS $$ BEGIN RETURN 1; END $$",
            "0A000",
            "PL/pgSQL functions cannot return type \"any\"",
        ),
        (
            "CREATE FUNCTION p6(void) RETURNS int LANGUAGE plpgsql AS $$ BEGIN RETURN 1; END $$",
            "0A000",
            "PL/pgSQL functions cannot accept type void",
        ),
        (
            "CREATE FUNCTION p7(int) RETURNS language_handler LANGUAGE plpgsql AS $$ BEGIN RETURN 1; END $$",
            "0A000",
            "PL/pgSQL functions cannot return type language_handler",
        ),
        (
            "CREATE FUNCTION p9(int) RETURNS anyarray LANGUAGE plpgsql AS $$ BEGIN RETURN 1; END $$",
            "42P13",
            "cannot determine result data type",
        ),
        (
            "CREATE FUNCTION p10(int) RETURNS anycompatible LANGUAGE sql AS $$ SELECT 1 $$",
            "42P13",
            "cannot determine result data type",
        ),
        (
            "CREATE FUNCTION p12(int) RETURNS internal LANGUAGE sql AS $$ SELECT 1 $$",
            "42P13",
            "unsafe use of pseudo-type \"internal\"",
        ),
        // an OUT parameter is a result, and the result is judged before
        // the arguments
        (
            "CREATE FUNCTION o1(int, OUT a int, OUT b internal) RETURNS record LANGUAGE sql \
             AS $$ SELECT 1, 2 $$",
            "42P13",
            "unsafe use of pseudo-type \"internal\"",
        ),
        (
            "CREATE FUNCTION o2(INOUT a internal) LANGUAGE sql AS $$ SELECT $1 $$",
            "42P13",
            "SQL functions cannot return type internal",
        ),
        (
            "CREATE FUNCTION q1(cstring) RETURNS cstring LANGUAGE plpgsql \
             AS $$ BEGIN RETURN 1; END $$",
            "0A000",
            "PL/pgSQL functions cannot return type cstring",
        ),
        (
            "CREATE FUNCTION q2(cstring) RETURNS cstring LANGUAGE sql AS $$ SELECT 1 $$",
            "42P13",
            "SQL functions cannot return type cstring",
        ),
    ] {
        let r = refused(&mut s, sql);
        assert_eq!((r.0.as_str(), r.1.as_str()), (code, message), "{sql}");
    }
    for sql in [
        "CREATE FUNCTION a4(anyelement) RETURNS int LANGUAGE sql AS $$ SELECT 1 $$",
        "CREATE FUNCTION a7(anycompatible) RETURNS int LANGUAGE sql AS $$ SELECT 1 $$",
        "CREATE FUNCTION r1(int) RETURNS record LANGUAGE sql AS $$ SELECT ROW(1) $$",
        "CREATE FUNCTION p1(record) RETURNS int LANGUAGE plpgsql AS $$ BEGIN RETURN 1; END $$",
        "CREATE FUNCTION p8(anyelement) RETURNS int LANGUAGE plpgsql AS $$ BEGIN RETURN 1; END $$",
        "CREATE FUNCTION p11(anyelement) RETURNS anyarray LANGUAGE sql AS $$ SELECT ARRAY[$1] $$",
    ] {
        ok(&mut s, sql);
    }
    let (e, detail) = err_detail(
        &mut s,
        "CREATE FUNCTION x1(int) RETURNS anyarray LANGUAGE sql AS $$ SELECT 1 $$",
    );
    assert_eq!(e, "42P13 cannot determine result data type");
    assert_eq!(
        detail,
        "A result of type anyarray requires at least one input of type anyelement, anyarray, \
         anynonarray, anyenum, anyrange, or anymultirange."
    );
    // an array of a type that does not exist is named with its brackets,
    // at the element's name
    let r = refused(
        &mut s,
        "CREATE FUNCTION g2(int, nosuch[]) RETURNS int LANGUAGE sql AS $$ SELECT 1 $$",
    );
    assert_eq!(
        (r.0.as_str(), r.1.as_str(), r.2.as_deref()),
        ("42704", "type nosuch[] does not exist", Some("25"))
    );
    child.kill().unwrap();
    child.wait().unwrap();
}
