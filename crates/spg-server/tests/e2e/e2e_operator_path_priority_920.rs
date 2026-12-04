//! 9.2.0 — a search path listing pg_catalog after a schema reaches that
//! schema's operator before a built-in one of the same symbol and types.
//!
//! With `ab_s.+ (int, int)` and `SET search_path = ab_s, pg_catalog,
//! public`, `1 + 2` ran the built-in addition and answered 3. A path that
//! does not list pg_catalog searches it first, so there the built-in still
//! answers. A view made under such a path binds the user operator and keeps
//! it under any later path. Expected values are PostgreSQL 18.6's for the
//! same statements; the view is read again after the server is killed, and
//! after a checkpoint and another kill.

use crate::e2e_drop_column_920::{across_restarts, one, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn a_schema_listed_before_pg_catalog_reaches_its_operator_first() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    for sql in [
        "CREATE SCHEMA ab_s",
        "CREATE TABLE pt (a int, b int)",
        "INSERT INTO pt VALUES (1, 2)",
        "CREATE FUNCTION ab_s.ab_plus(int, int) RETURNS int LANGUAGE sql AS 'SELECT 42'",
        "CREATE OPERATOR ab_s.+ (LEFTARG = int, RIGHTARG = int, FUNCTION = ab_s.ab_plus)",
        "CREATE FUNCTION ab_s.ab_neg(int) RETURNS int LANGUAGE sql AS 'SELECT 7'",
        "CREATE OPERATOR ab_s.- (RIGHTARG = int, FUNCTION = ab_s.ab_neg)",
    ] {
        ok(&mut s, sql);
    }
    let q = "SELECT 1 + 2, a + b, a + '5', - a, 1::bigint + 2, a + 2::bigint FROM pt";
    assert_eq!(one(&mut s, q), "3|3|6|-1|3|3");
    ok(&mut s, "SET search_path = ab_s, public");
    assert_eq!(one(&mut s, q), "3|3|6|-1|3|3");
    ok(&mut s, "SET search_path = ab_s, pg_catalog, public");
    assert_eq!(one(&mut s, q), "42|42|42|7|3|3");
    assert_eq!(one(&mut s, "SELECT 1 + '2', '2' + 1"), "42|42");
    ok(
        &mut s,
        "CREATE VIEW public.pv AS SELECT a + b AS s, - a AS n FROM public.pt",
    );
    ok(&mut s, "SET search_path = public, ab_s, pg_catalog");
    assert_eq!(one(&mut s, "SELECT 1 + 2, a + b FROM pt"), "42|42");
    ok(&mut s, "SET search_path = pg_catalog, ab_s");
    assert_eq!(one(&mut s, "SELECT 1 + 2"), "3");
    ok(&mut s, "RESET search_path");
    let mut child = across_restarts(&dir, child, |s| {
        ok(s, "SET search_path = public");
        assert_eq!(one(s, "SELECT * FROM pv"), "42|7");
        assert_eq!(
            one(s, "SELECT pg_get_viewdef('pv'::regclass)"),
            " SELECT (a OPERATOR(ab_s.+) b) AS s,\n    (OPERATOR(ab_s.-) a) AS n\n   FROM pt;"
        );
        ok(s, "SET search_path = ab_s, pg_catalog, public");
        assert_eq!(one(s, "SELECT * FROM pv"), "42|7");
        assert_eq!(
            one(s, "SELECT pg_get_viewdef('public.pv'::regclass)"),
            " SELECT (a + b) AS s,\n    (- a) AS n\n   FROM pt;"
        );
        ok(s, "RESET search_path");
    });
    child.kill().unwrap();
    child.wait().unwrap();
}
