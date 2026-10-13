//! 9.2.0 — a function signature written without a schema names the
//! built-in function of that signature before a user's in `public`, as on
//! PostgreSQL 18.6, where the search path reaches pg_catalog first unless
//! it lists it later. `DROP FUNCTION lower(text)` dropped the user's
//! `public.lower(text)`; it is refused as PG refuses it, and the user's is
//! dropped by its schema, or when the search path puts public first.

use crate::e2e_copy_903::{ok, rows, run};
use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::unique_dir;

#[test]
fn an_unqualified_signature_names_the_builtin_first() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    let mine = "CREATE FUNCTION public.lower(text) RETURNS text LANGUAGE sql AS 'SELECT ''mine'''";
    let count = "SELECT count(*) FROM pg_proc WHERE proname = 'lower' \
                 AND pronamespace = 'public'::regnamespace";
    ok(&mut s, mine);
    let refused =
        "2BP01: cannot drop function lower(text) because it is required by the database system";
    for sql in [
        "DROP FUNCTION lower(text)",
        "DROP FUNCTION IF EXISTS lower(text)",
        "DROP FUNCTION lower(text), public.lower(text)",
    ] {
        let r = run(&mut s, sql, "");
        assert_eq!(r.error.as_deref(), Some(refused), "{sql}");
    }
    assert_eq!(rows(&mut s, "SELECT public.lower('ABC')"), "mine\n");
    ok(&mut s, "COMMENT ON FUNCTION lower(text) IS 'x'");
    let comment = "SELECT obj_description('public.lower(text)'::regprocedure, 'pg_proc')";
    assert_eq!(rows(&mut s, comment), "\n");
    // public listed ahead of pg_catalog finds the user's
    ok(&mut s, "SET search_path = public, pg_catalog");
    ok(&mut s, "DROP FUNCTION lower(text)");
    assert_eq!(rows(&mut s, count), "0\n");
    ok(&mut s, "RESET search_path");
    ok(&mut s, mine);
    ok(&mut s, "DROP FUNCTION public.lower(text)");
    assert_eq!(rows(&mut s, count), "0\n");
    // a signature no built-in has is the user's
    ok(
        &mut s,
        "CREATE FUNCTION public.upper(varchar) RETURNS text LANGUAGE sql AS 'SELECT ''mine'''",
    );
    ok(&mut s, "DROP FUNCTION upper(varchar)");
    child.kill().unwrap();
    child.wait().unwrap();
}
