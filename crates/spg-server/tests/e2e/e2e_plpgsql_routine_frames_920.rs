//! 9.2.0 — an error inside a PL/pgSQL function called from a query names
//! the function in its CONTEXT, one line for each routine it came up
//! through, innermost first, as on PostgreSQL 18.6. SPG sent no CONTEXT at
//! all for a function called from SELECT, and a DO block named only
//! itself; an exception handler's PG_EXCEPTION_CONTEXT reads the same lines.

use crate::e2e_copy_903::{ok, run};
use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::unique_dir;

#[test]
fn each_routine_an_error_passes_through_is_named() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE FUNCTION f() RETURNS int LANGUAGE plpgsql AS $$ BEGIN RETURN 1/0; END $$",
        "CREATE FUNCTION g() RETURNS int LANGUAGE plpgsql AS $$ BEGIN RETURN f() + 1; END $$",
        "CREATE FUNCTION h(x int) RETURNS int LANGUAGE plpgsql AS $$ BEGIN RETURN 10/x; END $$",
        "CREATE FUNCTION k() RETURNS int LANGUAGE plpgsql AS $$ BEGIN RETURN (SELECT f()); END $$",
        "CREATE FUNCTION m() RETURNS int LANGUAGE plpgsql AS \
         $$ DECLARE a int; BEGIN a := 1; RETURN a/0; END $$",
        "CREATE FUNCTION n() RETURNS SETOF int LANGUAGE plpgsql AS \
         $$ BEGIN RETURN NEXT 1; RETURN NEXT 1/0; END $$",
    ] {
        ok(&mut s, sql);
    }
    let f = "PL/pgSQL expression \"1/0\"\nPL/pgSQL function f() line 1 at RETURN";
    let g = format!("{f}\nPL/pgSQL function g() line 1 at RETURN");
    let perform = format!(
        "{g}\nSQL statement \"SELECT g()\"\nPL/pgSQL function inline_code_block line 1 at PERFORM"
    );
    let h = "PL/pgSQL function h(integer) line 1 at RETURN";
    for (sql, context) in [
        ("SELECT f()", String::from(f)),
        ("SELECT 1 + f()", String::from(f)),
        ("SELECT g()", g.clone()),
        ("SELECT h(0)", String::from(h)),
        ("SELECT h(x) FROM (VALUES (1), (0)) v(x)", String::from(h)),
        (
            "SELECT k()",
            format!(
                "{f}\nPL/pgSQL expression \"(SELECT f())\"\nPL/pgSQL function k() line 1 at RETURN"
            ),
        ),
        ("DO $$ BEGIN PERFORM g(); END $$", perform.clone()),
        (
            "SELECT m()",
            String::from("PL/pgSQL function m() line 1 at RETURN"),
        ),
        (
            "SELECT * FROM n()",
            String::from(
                "PL/pgSQL expression \"1/0\"\nPL/pgSQL function n() line 1 at RETURN NEXT",
            ),
        ),
    ] {
        let r = run(&mut s, sql, "");
        assert_eq!(r.error.as_deref(), Some("22012: division by zero"), "{sql}");
        assert_eq!(r.context.as_deref(), Some(context.as_str()), "{sql}");
    }
    let r = run(
        &mut s,
        "DO $$ DECLARE m text; c text; BEGIN PERFORM g(); EXCEPTION WHEN OTHERS THEN \
         GET STACKED DIAGNOSTICS m = MESSAGE_TEXT, c = PG_EXCEPTION_CONTEXT; \
         RAISE NOTICE '% | %', m, c; END $$",
        "",
    );
    assert_eq!(r.notices, [format!("division by zero | {perform}")]);
    child.kill().unwrap();
    child.wait().unwrap();
}
