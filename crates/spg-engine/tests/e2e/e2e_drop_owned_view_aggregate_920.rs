//! 9.2.0 — DROP OWNED takes an owned view, the owned SQL-standard function
//! whose body reads it, and the owned aggregate folding through that
//! function, quietly, as PostgreSQL 18.6 does.

use crate::e2e_fk_internal_triggers_920::run;
use spg_engine::Engine;

#[test]
fn drop_owned_takes_a_view_its_reader_and_the_aggregate_over_the_reader() {
    let mut e = Engine::new();
    for sql in [
        "CREATE ROLE alice",
        "CREATE TABLE t (a int)",
        "CREATE VIEW v AS SELECT a FROM t",
        "ALTER VIEW v OWNER TO alice",
        "CREATE FUNCTION sf(integer, integer) RETURNS integer LANGUAGE sql \
         BEGIN ATOMIC SELECT $1 + $2 + (SELECT count(*)::int FROM public.v); END",
        "ALTER FUNCTION sf(integer, integer) OWNER TO alice",
        "CREATE AGGREGATE agg(int) (sfunc = sf, stype = int)",
        "ALTER AGGREGATE agg(int) OWNER TO alice",
    ] {
        assert_eq!(run(&mut e, sql), "", "{sql}");
    }
    let _ = e.take_notices();
    assert_eq!(run(&mut e, "DROP OWNED BY alice"), "");
    assert!(e.take_notices().is_empty());
    assert_eq!(
        run(
            &mut e,
            "SELECT count(*) FROM pg_proc WHERE proname IN ('sf', 'agg')"
        ),
        "0"
    );
    assert_eq!(
        run(&mut e, "SELECT count(*) FROM pg_class WHERE relname = 'v'"),
        "0"
    );
}
