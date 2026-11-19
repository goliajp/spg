//! 9.2.0 — every built-in overload a call reaches is in `pg_proc`, as
//! PostgreSQL 18.6 lists it: 412 more (`area(box)`, `format_type(oid,
//! integer)`, `textlen(text)` …), so `::regprocedure`, a privilege check
//! and `\df` find what a call finds. Expected values are PostgreSQL 18.6's.

use crate::e2e_fk_internal_triggers_920::run;
use spg_engine::Engine;

#[test]
fn a_function_a_call_reaches_is_in_pg_proc() {
    let mut e = Engine::new();
    for (sql, want) in [
        (
            "SELECT 'area(box)'::regprocedure::oid, 'textlen(text)'::regprocedure::oid, \
             'format_type(oid, integer)'::regprocedure",
            "975|1257|format_type(oid,integer)",
        ),
        (
            "SELECT oid, proname, pronargs, prorettype::regtype, proargtypes::text FROM pg_proc \
             WHERE oid IN (975, 1081, 1257) ORDER BY oid",
            "975|area|1|double precision|603\n1081|format_type|2|text|26 23\n1257|textlen|1|integer|25",
        ),
        (
            "SELECT has_function_privilege('textlen(text)', 'execute')",
            "t",
        ),
        // its volatility, parallel safety, strictness and description are PostgreSQL's
        (
            "SELECT provolatile, proparallel, proisstrict, obj_description(1081, 'pg_proc') \
             FROM pg_proc WHERE oid = 1081",
            "s|s|f|format a type oid and atttypmod to canonical SQL",
        ),
        // and so are every other built-in's: now() is stable, random() volatile and restricted
        (
            "SELECT provolatile, proparallel FROM pg_proc WHERE oid = 'now()'::regprocedure",
            "s|s",
        ),
        (
            "SELECT provolatile, proparallel FROM pg_proc WHERE oid = 'random()'::regprocedure",
            "v|r",
        ),
    ] {
        assert_eq!(run(&mut e, sql), want, "{sql}");
    }
}
