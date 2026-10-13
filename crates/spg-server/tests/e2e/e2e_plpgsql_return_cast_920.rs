//! 9.2.0 — a PL/pgSQL function's return value that does not convert to its
//! declared type is an error, with PostgreSQL 18.6's CONTEXT `… while
//! casting return value to function's return type` and no position in the
//! calling statement; SPG returned NULL. A type modifier on the result
//! (`RETURNS varchar(3)`, inside `RETURNS TABLE (…)` too) is read and
//! dropped, as PG drops it; SPG refused it as a syntax error.

use crate::e2e_copy_903::{ok, rows, run};
use crate::e2e_drop_column_920::start;
use crate::e2e_error_position_900::{field, query};
use crate::e2e_table_locks_920::unique_dir;

#[test]
fn a_return_value_that_does_not_convert_is_an_error() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    let f = |name: &str, returns: &str, body: &str| {
        format!("CREATE FUNCTION {name} RETURNS {returns} LANGUAGE plpgsql AS $$ {body} $$")
    };
    for sql in [
        f("r1()", "int", "DECLARE s text := '2y'; BEGIN RETURN s; END"),
        f("r2()", "int", "BEGIN RETURN 'zz'; END"),
        f("r3()", "int", "BEGIN RETURN 1.7; END"),
        f(
            "r4()",
            "date",
            "DECLARE s text := 'abc'; BEGIN RETURN s; END",
        ),
        f(
            "r5()",
            "smallint",
            "DECLARE s int := 99999; BEGIN RETURN s; END",
        ),
        f("r6()", "varchar(3)", "BEGIN RETURN 'abcdef'; END"),
        f("r7()", "numeric(5,2)", "BEGIN RETURN 123456; END"),
        f("r8(x text)", "int", "BEGIN RETURN x; END"),
        f("r9()", "boolean", "BEGIN RETURN 'maybe'; END"),
        String::from(
            "CREATE FUNCTION m4() RETURNS TABLE (a varchar(2), b numeric(4,1)) LANGUAGE sql \
             AS $$ SELECT 'xyz'::varchar, 1.25::numeric $$",
        ),
    ] {
        ok(&mut s, &sql);
    }
    assert_eq!(
        rows(&mut s, "SELECT r3(), r6(), r7(), r8('5'), r8(NULL)"),
        "2|abcdef|123456|5|\n"
    );
    assert_eq!(rows(&mut s, "SELECT * FROM m4()"), "xyz|1.25\n");
    ok(
        &mut s,
        "CREATE FUNCTION so() RETURNS SETOF varchar(3) LANGUAGE sql \
         AS $$ SELECT 'abcd'::varchar $$",
    );
    assert_eq!(rows(&mut s, "SELECT * FROM so()"), "abcd\n");
    assert_eq!(
        rows(&mut s, "SELECT pg_get_function_result('r6'::regproc)"),
        "character varying\n"
    );
    let casting = |r: &str| {
        format!("PL/pgSQL function {r} while casting return value to function's return type")
    };
    for (sql, error, context) in [
        (
            "SELECT r1()",
            "22P02: invalid input syntax for type integer: \"2y\"",
            casting("r1()"),
        ),
        (
            "SELECT r2()",
            "22P02: invalid input syntax for type integer: \"zz\"",
            casting("r2()"),
        ),
        (
            "SELECT * FROM r2()",
            "22P02: invalid input syntax for type integer: \"zz\"",
            casting("r2()"),
        ),
        (
            "SELECT r4()",
            "22007: invalid input syntax for type date: \"abc\"",
            casting("r4()"),
        ),
        (
            "SELECT r5()",
            "22003: smallint out of range",
            casting("r5()"),
        ),
        (
            "SELECT r9()",
            "22P02: invalid input syntax for type boolean: \"maybe\"",
            casting("r9()"),
        ),
        (
            "DO $$ BEGIN PERFORM r1(); END $$",
            "22P02: invalid input syntax for type integer: \"2y\"",
            format!(
                "{}\nSQL statement \"SELECT r1()\"\n\
                 PL/pgSQL function inline_code_block line 1 at PERFORM",
                casting("r1()")
            ),
        ),
    ] {
        let r = run(&mut s, sql, "");
        assert_eq!(r.error.as_deref(), Some(error), "{sql}");
        assert_eq!(r.context.as_deref(), Some(context.as_str()), "{sql}");
    }
    // raised inside the function: nothing in the statement is pointed at
    let msgs = query(&mut s, "SELECT r8('q')");
    let e = msgs.iter().find(|m| m.ty == b'E').expect("error");
    assert_eq!(
        field(&e.body, b'M').as_deref(),
        Some("invalid input syntax for type integer: \"q\"")
    );
    assert_eq!(field(&e.body, b'W'), Some(casting("r8(text)")));
    assert_eq!(field(&e.body, b'P'), None);
    child.kill().unwrap();
    child.wait().unwrap();
}
