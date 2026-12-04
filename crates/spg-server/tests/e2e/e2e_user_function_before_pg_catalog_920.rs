//! 9.2.0 — a user function in a schema the search path lists before an
//! explicit `pg_catalog` is called ahead of the built-in of the same name
//! and argument types, and a view made under that path keeps calling it.
//!
//! 9.1.0 called the built-in `abs(integer)` here, in a query and in a view.
//! Expected values are PostgreSQL 18.6's for the same statements; the view
//! is read again after the server is killed, and after a checkpoint and
//! another kill.

use crate::e2e_drop_column_920::{across_restarts, one, start};
use crate::e2e_table_locks_920::{err_detail, ok, unique_dir};

#[test]
fn a_schema_before_pg_catalog_wins_over_the_builtin() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    for sql in [
        "CREATE SCHEMA s1",
        "CREATE TABLE ot (a int)",
        "INSERT INTO ot VALUES (3)",
        "CREATE FUNCTION s1.abs(int) RETURNS int LANGUAGE sql IMMUTABLE AS 'SELECT 42'",
        "SET search_path = s1, pg_catalog, public",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(one(&mut s, "SELECT abs(a) FROM public.ot"), "42");
    // an exact built-in overload still wins over a user one needing a cast
    assert_eq!(
        one(&mut s, "SELECT abs(-3::bigint), abs(-3::smallint)"),
        "3|3"
    );
    ok(
        &mut s,
        "CREATE VIEW public.vfn3 AS SELECT abs(a) ab, pg_typeof(abs(a)) FROM public.ot",
    );
    ok(&mut s, "SET search_path = pg_catalog, s1, public");
    assert_eq!(one(&mut s, "SELECT abs(a) FROM public.ot"), "3");
    ok(&mut s, "SET search_path = s1, public");
    assert_eq!(one(&mut s, "SELECT abs(a) FROM public.ot"), "3");
    let mut child = across_restarts(&dir, child, |s| {
        ok(s, "RESET search_path");
        assert_eq!(one(s, "SELECT * FROM vfn3"), "42|integer");
        assert_eq!(
            one(s, "SELECT pg_get_viewdef('vfn3'::regclass)"),
            " SELECT s1.abs(a) AS ab,\n    pg_typeof(s1.abs(a)) AS pg_typeof\n   FROM ot;"
        );
        ok(s, "SET search_path = ''");
        assert_eq!(one(s, "SELECT * FROM public.vfn3"), "42|integer");
        ok(s, "RESET search_path");
        let (msg, _) = err_detail(s, "DROP FUNCTION s1.abs(int)");
        assert_eq!(
            msg,
            "2BP01 cannot drop function s1.abs(integer) because other objects depend on it"
        );
    });
    child.kill().unwrap();
    child.wait().unwrap();
}
