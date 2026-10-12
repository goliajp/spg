//! 9.2.0 — a PL/pgSQL expression that calls a user function (`y :=
//! f()`, `IF f(2) = 4`) gets its value, as on PostgreSQL 18.6, in a DO
//! block and in a function's body; SPG answered `function f() does not
//! exist`, every release. An error inside the call names the routines it
//! came up through.

use crate::e2e_copy_903::{ok, rows, run};
use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::unique_dir;

#[test]
fn an_expression_calls_a_user_function() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE FUNCTION f() RETURNS int LANGUAGE plpgsql AS $$ BEGIN RETURN 7; END $$",
        "CREATE FUNCTION d(x int) RETURNS int LANGUAGE plpgsql AS $$ BEGIN RETURN x * 2; END $$",
        "CREATE FUNCTION g() RETURNS int LANGUAGE plpgsql AS $$ BEGIN RETURN f() + 1; END $$",
        "CREATE FUNCTION g2() RETURNS int LANGUAGE plpgsql AS \
         $$ DECLARE a int; BEGIN a := f(); RETURN a + 1; END $$",
        "CREATE FUNCTION z() RETURNS int LANGUAGE plpgsql AS $$ BEGIN RETURN 1/0; END $$",
    ] {
        ok(&mut s, sql);
    }
    for (body, notice) in [
        ("DECLARE y int; BEGIN y := f(); RAISE NOTICE '%', y;", "7"),
        ("DECLARE y int; BEGIN y := g2(); RAISE NOTICE '%', y;", "8"),
        (
            "DECLARE y int; BEGIN y := d(3) + d(4); RAISE NOTICE '%', y;",
            "14",
        ),
        ("BEGIN IF d(2) = 4 THEN RAISE NOTICE 'yes'; END IF;", "yes"),
    ] {
        let r = run(&mut s, &format!("DO $$ {body} END $$"), "");
        assert!(r.error.is_none(), "{body}: {:?}", r.error);
        assert_eq!(r.notices, [notice], "{body}");
    }
    assert_eq!(rows(&mut s, "SELECT g(), g2()"), "8|8\n");
    let r = run(&mut s, "DO $$ DECLARE y int; BEGIN y := z(); END $$", "");
    assert_eq!(r.error.as_deref(), Some("22012: division by zero"));
    assert_eq!(
        r.context.as_deref(),
        Some(
            "PL/pgSQL expression \"1/0\"\nPL/pgSQL function z() line 1 at RETURN\n\
             PL/pgSQL function inline_code_block line 1 at assignment"
        )
    );
    child.kill().unwrap();
    child.wait().unwrap();
}
