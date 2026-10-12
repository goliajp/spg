//! 9.2.0 — a user function with a VARIADIC last parameter, as PostgreSQL
//! 18.6 runs it: a call's trailing arguments (at least one) gather into
//! the array, `VARIADIC arr` passes the array as it is (an empty one too),
//! and `pg_proc` shows the mode, `provariadic` and the argument list with
//! VARIADIC. SPG lost the keyword at CREATE, and no call found the
//! function.

use crate::e2e_drop_column_920::{one, start};
use crate::e2e_error_position_900::{field, query};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn variadic_user_functions() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE FUNCTION vs(VARIADIC v int[]) RETURNS int LANGUAGE sql AS \
         'SELECT coalesce(array_length(v, 1), 0) * 100 + coalesce(v[1], 0)'",
        "CREATE FUNCTION vp(sep text, VARIADIC parts text[]) RETURNS text LANGUAGE plpgsql AS $$ \
         BEGIN RETURN array_to_string(parts, sep); END $$",
    ] {
        ok(&mut s, sql);
    }
    for (sql, want) in [
        (
            "SELECT concat_ws('|', vs(7, 8, 9), vs(5), vs(VARIADIC ARRAY[4, 5]), \
             vs(VARIADIC ARRAY[]::int[]))",
            "307|105|204|0",
        ),
        (
            "SELECT vp('-', 'a', 'b', 'c') || ' ' || vp('+', VARIADIC ARRAY['x', 'y'])",
            "a-b-c x+y",
        ),
        (
            "SELECT string_agg(concat_ws('|', proname, provariadic::regtype, proallargtypes::text, \
             proargmodes::text, pg_get_function_arguments(oid)), ';' ORDER BY proname) \
             FROM pg_proc WHERE proname IN ('vs', 'vp')",
            "vp|text|{25,1009}|{i,v}|sep text, VARIADIC parts text[];\
             vs|integer|{1007}|{v}|VARIADIC v integer[]",
        ),
        ("SELECT 'vs(int[])'::regprocedure::text", "vs(integer[])"),
    ] {
        assert_eq!(one(&mut s, sql), want, "{sql}");
    }
    // the gathered part takes one argument at least
    let msgs = query(&mut s, "SELECT vp('x', 'y') IS NULL, vp(1::text, 'a', 'b')");
    assert!(msgs.iter().all(|m| m.ty != b'E'));
    let msgs = query(&mut s, "SELECT vs()");
    let e = msgs.iter().find(|m| m.ty == b'E').unwrap();
    assert_eq!(field(&e.body, b'C').as_deref(), Some("42883"));
    ok(&mut s, "DROP FUNCTION vs(int[])");
    child.kill().unwrap();
    child.wait().unwrap();
}
