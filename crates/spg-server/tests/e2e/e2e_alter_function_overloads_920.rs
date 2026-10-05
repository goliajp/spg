//! 9.2.0 — `ALTER FUNCTION f(text) RENAME TO g` renames the one overload
//! its signature names, and a bare name that several functions share is
//! refused with PostgreSQL's HINT (SPG sent it as a DETAIL). Expected
//! values are PostgreSQL 18.6's.

use crate::e2e_drop_column_920::{err, one, start};
use crate::e2e_error_position_900::{field, query};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn a_signature_picks_the_overload() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE FUNCTION f(int) RETURNS int LANGUAGE sql AS 'SELECT 1'",
        "CREATE FUNCTION f(text) RETURNS int LANGUAGE sql AS 'SELECT 2'",
        "ALTER FUNCTION f(text) RENAME TO g",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(one(&mut s, "SELECT f(1), g('x')"), "1|2");
    ok(
        &mut s,
        "CREATE FUNCTION g(int) RETURNS int LANGUAGE sql AS 'SELECT 3'",
    );
    let msgs = query(&mut s, "ALTER FUNCTION g RENAME TO k");
    let e = msgs.iter().find(|m| m.ty == b'E').expect("refused");
    assert_eq!(
        field(&e.body, b'M').as_deref(),
        Some("function name \"g\" is not unique")
    );
    assert_eq!(
        field(&e.body, b'H').as_deref(),
        Some("Specify the argument list to select the function unambiguously.")
    );
    assert_eq!(field(&e.body, b'D'), None);
    assert_eq!(
        err(&mut s, "ALTER FUNCTION g(bigint) RENAME TO z"),
        "42883 function g(bigint) does not exist"
    );
    ok(&mut s, "ALTER FUNCTION g(int) RENAME TO g2");
    assert_eq!(
        one(
            &mut s,
            "SELECT string_agg(proname || '(' || pg_get_function_identity_arguments(oid) || ')', ' ' \
             ORDER BY proname) FROM pg_proc WHERE proname IN ('f', 'g', 'g2')"
        ),
        "f(integer) g(text) g2(integer)"
    );
    let _ = child.kill();
}
