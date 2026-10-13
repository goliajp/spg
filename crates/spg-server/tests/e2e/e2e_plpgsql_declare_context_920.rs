//! 9.2.0 — an error raised by a DECLARE's initial value names the line of
//! that declaration in CONTEXT, `during statement block local variable
//! initialization`, as on PostgreSQL 18.6, with the expression quoted when
//! it fails as a constant. SPG sent no CONTEXT for it. Lines count from the
//! first line of the body, a blank one after `$$` included; SPG counted
//! from the first non-blank line in a function, one short of PG.

use crate::e2e_copy_903::{ok, run};
use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::unique_dir;

const INIT: &str = "during statement block local variable initialization";

#[test]
fn a_failing_initial_value_names_its_declaration() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE FUNCTION d1() RETURNS int LANGUAGE plpgsql AS $$\n\
         DECLARE x int := 1/0;\nBEGIN RETURN x; END $$",
        "CREATE FUNCTION d2() RETURNS int LANGUAGE plpgsql AS $$\nDECLARE\n  a int := 1;\n  \
         b int\n    := a / 0;\nBEGIN RETURN b; END $$",
        "CREATE FUNCTION d3() RETURNS int LANGUAGE plpgsql AS $$\nBEGIN\n  \
         DECLARE y int := 'abc';\n  BEGIN RETURN y; END;\nEND $$",
        "CREATE FUNCTION d4() RETURNS int LANGUAGE plpgsql AS $$\n<<lbl>>\nDECLARE\n  \
         a int NOT NULL := NULL;\nBEGIN RETURN a; END $$",
        "CREATE FUNCTION d5() RETURNS int LANGUAGE plpgsql AS \
         $$ DECLARE a int := (SELECT 1/0); BEGIN RETURN a; END $$",
        "CREATE FUNCTION g() RETURNS int LANGUAGE plpgsql AS $$\nDECLARE v int := 1;\nBEGIN\n  \
         v := v / 0;\n  RETURN v;\nEND $$",
        "CREATE FUNCTION r() RETURNS int LANGUAGE plpgsql AS $$\nBEGIN\n  RETURN 1/0;\nEND $$",
        "CREATE TABLE tt (a int)",
        "CREATE FUNCTION tf() RETURNS trigger LANGUAGE plpgsql AS $$\nDECLARE\n  \
         k int := NEW.a / 0;\nBEGIN RETURN NEW; END $$",
        "CREATE TRIGGER tr BEFORE INSERT ON tt FOR EACH ROW EXECUTE FUNCTION tf()",
    ] {
        ok(&mut s, sql);
    }
    let div = "22012: division by zero";
    let abc = "22P02: invalid input syntax for type integer: \"abc\"";
    let null = "22004: null value cannot be assigned to variable \"a\" declared NOT NULL";
    for (sql, error, context) in [
        (
            "SELECT d1()",
            div,
            format!("PL/pgSQL expression \"1/0\"\nPL/pgSQL function d1() line 2 {INIT}"),
        ),
        (
            "SELECT d2()",
            div,
            format!("PL/pgSQL function d2() line 4 {INIT}"),
        ),
        (
            "SELECT d3()",
            abc,
            format!("PL/pgSQL function d3() line 3 {INIT}"),
        ),
        (
            "SELECT d4()",
            null,
            format!("PL/pgSQL function d4() line 4 {INIT}"),
        ),
        (
            "SELECT d5()",
            div,
            format!("PL/pgSQL expression \"(SELECT 1/0)\"\nPL/pgSQL function d5() line 1 {INIT}"),
        ),
        (
            "SELECT r()",
            div,
            String::from("PL/pgSQL expression \"1/0\"\nPL/pgSQL function r() line 3 at RETURN"),
        ),
        (
            "SELECT g()",
            div,
            String::from("PL/pgSQL function g() line 4 at assignment"),
        ),
        (
            "DO $$\nDECLARE\n  q int := 1;\n  r int := q/0;\nBEGIN END $$",
            div,
            format!("PL/pgSQL function inline_code_block line 4 {INIT}"),
        ),
        (
            "DO $$ DECLARE q int := 2/0; BEGIN END $$",
            div,
            format!(
                "PL/pgSQL expression \"2/0\"\nPL/pgSQL function inline_code_block line 1 {INIT}"
            ),
        ),
        (
            "INSERT INTO tt VALUES (1)",
            div,
            format!("PL/pgSQL function tf() line 3 {INIT}"),
        ),
    ] {
        let r = run(&mut s, sql, "");
        assert_eq!(r.error.as_deref(), Some(error), "{sql}");
        assert_eq!(r.context.as_deref(), Some(context.as_str()), "{sql}");
    }
    // a handler reads the same lines
    let r = run(
        &mut s,
        "DO $$\nDECLARE c text;\nBEGIN\n  BEGIN\n    DECLARE\n      w int := 1/0;\n    \
         BEGIN NULL; END;\n  EXCEPTION WHEN OTHERS THEN\n    \
         GET STACKED DIAGNOSTICS c = PG_EXCEPTION_CONTEXT;\n    RAISE NOTICE '%', c;\n  END;\nEND $$",
        "",
    );
    assert_eq!(
        r.notices,
        [format!(
            "PL/pgSQL expression \"1/0\"\nPL/pgSQL function inline_code_block line 6 {INIT}"
        )]
    );
    child.kill().unwrap();
    child.wait().unwrap();
}
