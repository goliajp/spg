//! 9.2.0 — the functions pgvector and hstore bring are in `pg_proc` while
//! the extension is installed, as their members in `pg_depend` (so pg_dump
//! leaves them to the extension), and are named by signature in
//! `regprocedure`: SPG listed none, and `'l2_distance(vector,vector)'::
//! regprocedure` said `type "vector" does not exist`. A user function's
//! extension-typed parameter is written with its schema where the path does
//! not reach it, as pg_dump needs (9.1.0 wrote `hstore`, and the dump did
//! not restore). Expected values are PostgreSQL 18.4 with pgvector 0.8.2's,
//! but for the functions over sparsevec and ghstore, types SPG lacks.

use crate::e2e_fk_internal_triggers_920::run;
use spg_engine::Engine;

#[test]
fn an_installed_extensions_functions_are_in_pg_proc() {
    let mut e = Engine::new();
    let members = "SELECT e.extname, count(*) FROM pg_proc p JOIN pg_depend d \
                   ON d.classid = 'pg_proc'::regclass AND d.objid = p.oid AND d.deptype = 'e' \
                   JOIN pg_extension e ON e.oid = d.refobjid GROUP BY 1 ORDER BY 1";
    let named = "SELECT proname, pg_get_function_identity_arguments(oid), prorettype::regtype, \
                 prokind, provolatile, proisstrict, proretset FROM pg_proc \
                 WHERE proname IN ('vector_dims', 'each', 'akeys', 'avg') \
                 AND pronamespace = 'public'::regnamespace ORDER BY 1, 2";
    for (sql, want) in [
        (
            "SELECT count(*) FROM pg_proc WHERE proname = 'vector_dims'",
            "0".into(),
        ),
        ("CREATE EXTENSION vector", String::new()),
        ("CREATE EXTENSION hstore", String::new()),
        (members, "hstore|56\nvector|79".into()),
        (
            named,
            "akeys|hstore|text[]|f|i|t|f\n\
             avg|halfvec|halfvec|a|i|f|f\n\
             avg|vector|vector|a|i|f|f\n\
             each|hs hstore, OUT key text, OUT value text|record|f|i|t|t\n\
             vector_dims|halfvec|integer|f|i|t|f\n\
             vector_dims|vector|integer|f|i|t|f"
                .into(),
        ),
        (
            "SELECT proargnames, proargmodes, proallargtypes::regtype[] FROM pg_proc WHERE proname = 'each' \
             AND pronamespace = 'public'::regnamespace",
            "{hs,key,value}|{i,o,o}|{hstore,text,text}".into(),
        ),
        (
            "SELECT 'l2_distance(vector,vector)'::regprocedure, \
             pg_get_function_result('l2_distance(vector,vector)'::regprocedure)",
            "l2_distance(vector,vector)|double precision".into(),
        ),
        (
            "SELECT pg_get_function_result(oid) FROM pg_proc WHERE proname = 'each' \
             AND pronamespace = 'public'::regnamespace",
            "SETOF record".into(),
        ),
        // a user function's extension-typed parameter, as pg_dump reads it
        (
            "CREATE FUNCTION my_keys(x hstore) RETURNS hstore[] LANGUAGE sql AS 'select array[x]'",
            String::new(),
        ),
        ("SET search_path = ''", String::new()),
        (
            "SELECT pg_get_function_arguments(oid), pg_get_function_result(oid) FROM pg_proc \
             WHERE proname = 'my_keys'",
            "x public.hstore|public.hstore[]".into(),
        ),
        ("RESET search_path", String::new()),
        ("DROP FUNCTION my_keys(hstore)", String::new()),
        ("DROP EXTENSION hstore", String::new()),
        (members, "vector|79".into()),
    ] {
        assert_eq!(run(&mut e, sql), want, "{sql}");
    }
}
