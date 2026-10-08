//! 9.2.0 — argument defaults of functions and procedures.
//!
//! `CREATE FUNCTION f(a int, b int DEFAULT 10)` was a syntax error, so a
//! dump carrying one did not restore. Expected values are PostgreSQL
//! 18.6's for the same statements; the routines are called again after a
//! kill, and after a checkpoint and a kill.

use crate::e2e_drop_column_920::{across_restarts, err, one, reconnect, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn a_call_that_leaves_an_argument_out_takes_its_default() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    for sql in [
        "CREATE FUNCTION fd(a int, b int DEFAULT 10, c text = 'z') RETURNS text LANGUAGE sql \
         AS $$ SELECT a || ':' || b || ':' || c $$",
        "CREATE FUNCTION fe(a int DEFAULT 1 + 2, b int[] DEFAULT ARRAY[1,2]) RETURNS text \
         LANGUAGE sql AS $$ SELECT a || ':' || b::text $$",
        "CREATE TABLE dt (a int, b int, c text)",
        "CREATE PROCEDURE pd(a int, b int DEFAULT 10, c text DEFAULT 'z') LANGUAGE sql \
         AS $$ INSERT INTO dt VALUES (a, b, c) $$",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(
        err(
            &mut s,
            "CREATE FUNCTION fbad(a int DEFAULT 1, b int) RETURNS int LANGUAGE sql AS $$ SELECT 1 $$"
        ),
        "42P13 input parameters after one with a default value must also have defaults"
    );
    let mut child = across_restarts(&dir, child, |s| {
        assert_eq!(
            ok(
                s,
                "SELECT fd(1) || ' ' || fd(1, 2) || ' ' || fd(1, 2, 'q') || ' ' \
                 || fd(1, c => 'n') || ' ' || fd(a => 5) || ' ' || fe()"
            ),
            ["1:10:z 1:2:z 1:2:q 1:10:n 5:10:z 3:{1,2}"]
        );
        assert_eq!(
            ok(
                s,
                "SELECT pronargs || '|' || pronargdefaults || '|' || \
                 pg_get_function_arguments(oid) || '|' || pg_get_function_identity_arguments(oid) \
                 FROM pg_proc WHERE proname = 'fd'"
            ),
            [
                "3|2|a integer, b integer DEFAULT 10, c text DEFAULT 'z'::text|a integer, b integer, c text"
            ]
        );
        assert_eq!(
            one(s, "SELECT pg_get_function_arguments('fe'::regproc)"),
            "a integer DEFAULT (1 + 2), b integer[] DEFAULT ARRAY[1, 2]"
        );
        assert_eq!(
            one(s, "SELECT pg_get_functiondef('fd'::regproc)"),
            "CREATE OR REPLACE FUNCTION public.fd(a integer, b integer DEFAULT 10, c text DEFAULT \
             'z'::text)\n RETURNS text\n LANGUAGE sql\nAS $function$ SELECT a || ':' || b || ':' \
             || c $function$\n"
        );
        assert_eq!(
            one(s, "SELECT pg_get_functiondef('pd'::regproc)"),
            "CREATE OR REPLACE PROCEDURE public.pd(IN a integer, IN b integer DEFAULT 10, \
             IN c text DEFAULT 'z'::text)\n LANGUAGE sql\nAS $procedure$ INSERT INTO dt \
             VALUES (a, b, c) $procedure$\n"
        );
        ok(s, "CALL pd(1)");
        ok(s, "CALL pd(2, c => 'k')");
        assert_eq!(
            ok(s, "SELECT a || '|' || b || '|' || c FROM dt ORDER BY a"),
            ["1|10|z", "2|10|k"]
        );
        ok(s, "DELETE FROM dt");
    });
    let mut s = reconnect(&dir);
    ok(
        &mut s,
        "CREATE FUNCTION fd(a int) RETURNS text LANGUAGE sql AS $$ SELECT 'one' $$",
    );
    assert_eq!(
        err(&mut s, "SELECT fd(1)"),
        "42725 function fd(integer) is not unique"
    );
    assert_eq!(
        err(&mut s, "SELECT fd()"),
        "42883 function fd() does not exist"
    );
    child.kill().unwrap();
    child.wait().unwrap();
}
