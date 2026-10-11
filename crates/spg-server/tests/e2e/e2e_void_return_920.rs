//! 9.2.0 — CREATE FUNCTION refuses a RETURN with a value in a PL/pgSQL
//! function that returns void, pointing at the value, as PostgreSQL 18.6
//! does (42804) unless `check_function_bodies` is off. SPG made it.

use crate::e2e_error_position_900::{field, query};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn a_void_function_returns_nothing() {
    let dir = unique_dir();
    let (mut child, mut s) = crate::e2e_drop_column_920::start(&dir);
    for (sql, at) in [
        (
            "CREATE FUNCTION vx() RETURNS void LANGUAGE plpgsql AS $$ BEGIN RETURN 1; END $$",
            "1; END",
        ),
        (
            "CREATE FUNCTION vy() RETURNS void LANGUAGE plpgsql AS $$\nBEGIN\n  IF true THEN\n    \
             RETURN 'a' || 'b';\n  END IF;\nEND $$",
            "'a'",
        ),
        (
            "CREATE FUNCTION vw() RETURNS void LANGUAGE plpgsql AS $q$ \
             BEGIN BEGIN RETURN NULL; END; END $q$",
            "NULL;",
        ),
    ] {
        let msgs = query(&mut s, sql);
        let e = msgs.iter().find(|m| m.ty == b'E').expect(sql);
        assert_eq!(field(&e.body, b'C').as_deref(), Some("42804"), "{sql}");
        assert_eq!(
            field(&e.body, b'M').as_deref(),
            Some("RETURN cannot have a parameter in function returning void"),
            "{sql}"
        );
        let want = sql[..sql.find(at).unwrap()].chars().count() + 1;
        assert_eq!(field(&e.body, b'P'), Some(want.to_string()), "{sql}");
    }
    ok(
        &mut s,
        "CREATE FUNCTION vz() RETURNS void LANGUAGE plpgsql AS $$ BEGIN RETURN; END $$",
    );
    ok(&mut s, "SET check_function_bodies = off");
    ok(
        &mut s,
        "CREATE FUNCTION vo() RETURNS void LANGUAGE plpgsql AS $$ BEGIN RETURN 1; END $$",
    );
    child.kill().unwrap();
    child.wait().unwrap();
}
