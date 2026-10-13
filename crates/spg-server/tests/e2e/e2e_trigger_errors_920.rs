//! 9.2.0 — an error in a trigger's body reaches the client as PostgreSQL
//! 18.6 sends it: its own message and SQLSTATE, and a CONTEXT naming the
//! function and the line. SPG sent `function "tf": expression eval failed:
//! …`, with the schema separator of the function's key in it for a
//! function outside public, and no CONTEXT.

use crate::e2e_copy_903::{ok, run};
use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::unique_dir;

#[test]
fn a_trigger_error_reads_as_postgresql_sends_it() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    ok(&mut s, "CREATE TABLE t (a int, b int)");
    ok(&mut s, "CREATE SCHEMA s");
    let at = |f: &str, kind: &str| format!("PL/pgSQL function {f}() line 1 at {kind}");
    for (name, timing, body, error, context) in [
        (
            "tf",
            "BEFORE",
            "NEW.b := 1/0; RETURN NEW;",
            "22012: division by zero",
            format!(
                "PL/pgSQL assignment \"NEW.b := 1/0\"\n{}",
                at("tf", "assignment")
            ),
        ),
        (
            "tf2",
            "BEFORE",
            "NEW.b := 1/NEW.b; RETURN NEW;",
            "22012: division by zero",
            at("tf2", "assignment"),
        ),
        (
            "tf3",
            "AFTER",
            "RAISE EXCEPTION 'no %', NEW.a USING ERRCODE = '23514';",
            "23514: no 1",
            at("tf3", "RAISE"),
        ),
        (
            "tf4",
            "BEFORE",
            "NEW.b := nosuch_col; RETURN NEW;",
            "42703: column \"nosuch_col\" does not exist",
            at("tf4", "assignment"),
        ),
        (
            "s.tf5",
            "BEFORE",
            "NEW.b := 'x'::int; RETURN NEW;",
            "22P02: invalid input syntax for type integer: \"x\"",
            at("s.tf5", "assignment"),
        ),
    ] {
        ok(
            &mut s,
            &format!(
                "CREATE FUNCTION {name}() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN {body} END $$"
            ),
        );
        ok(
            &mut s,
            &format!(
                "CREATE TRIGGER tg {timing} INSERT ON t FOR EACH ROW EXECUTE FUNCTION {name}()"
            ),
        );
        let r = run(&mut s, "INSERT INTO t VALUES (1, 0)", "");
        assert_eq!(r.error.as_deref(), Some(error), "{name}");
        assert_eq!(r.context.as_deref(), Some(context.as_str()), "{name}");
        ok(&mut s, "DROP TRIGGER tg ON t");
    }
    child.kill().unwrap();
    child.wait().unwrap();
}
