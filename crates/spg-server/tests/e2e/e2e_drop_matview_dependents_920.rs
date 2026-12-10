//! 9.2.0 — DROP MATERIALIZED VIEW is refused while views, routines or a
//! column depend on the view, and CASCADE takes them; a restart, from the
//! log and from a checkpoint, leaves the same catalog. SPG dropped the
//! view alone. Expected values are PostgreSQL 18.6's.

use crate::e2e_drop_column_920::{across_restarts, one, start};
use crate::e2e_table_locks_920::{err_detail, ok, unique_dir};

const PROCS: &str = "SELECT string_agg(proname, ',' ORDER BY proname) FROM pg_proc \
                     WHERE proname IN ('f0','f1','f2','g')";
const RELS: &str = "SELECT string_agg(relname, ',' ORDER BY relname) FROM pg_class \
                    WHERE relname IN ('t','m','v1','m2','rt')";
const COLS: &str = "SELECT string_agg(attname, ',' ORDER BY attnum) FROM pg_attribute \
                    WHERE attrelid = 'rt'::regclass AND attnum > 0 AND NOT attisdropped";

#[test]
fn a_materialized_view_drop_takes_its_dependents_across_restarts() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    for sql in [
        "CREATE TABLE t (a int)",
        "INSERT INTO t VALUES (1), (2)",
        "CREATE MATERIALIZED VIEW m AS SELECT a FROM t",
        "CREATE VIEW v1 AS SELECT a FROM m",
        "CREATE MATERIALIZED VIEW m2 AS SELECT a FROM v1",
        "CREATE TABLE rt (k int, r m)",
        "CREATE FUNCTION f0(x m) RETURNS int LANGUAGE sql RETURN 1",
        "CREATE FUNCTION f1() RETURNS bigint LANGUAGE sql \
         BEGIN ATOMIC SELECT count(*) FROM public.m; END",
        "CREATE FUNCTION f2() RETURNS bigint LANGUAGE sql BEGIN ATOMIC SELECT f1(); END",
        "CREATE FUNCTION g() RETURNS bigint LANGUAGE sql \
         BEGIN ATOMIC SELECT count(*) FROM public.t; END",
    ] {
        ok(&mut s, sql);
    }
    let (head, detail) = err_detail(&mut s, "DROP MATERIALIZED VIEW m");
    assert_eq!(
        head,
        "2BP01 cannot drop materialized view m because other objects depend on it"
    );
    assert_eq!(
        detail,
        "column r of table rt depends on type m\n\
         function f0(m) depends on type m\n\
         view v1 depends on materialized view m\n\
         materialized view m2 depends on view v1\n\
         function f1() depends on materialized view m\n\
         function f2() depends on function f1()"
    );
    ok(&mut s, "DROP MATERIALIZED VIEW m CASCADE");
    let mut child = across_restarts(&dir, child, |s| {
        assert_eq!(one(s, PROCS), "g");
        assert_eq!(one(s, RELS), "rt,t");
        assert_eq!(one(s, COLS), "k");
        assert_eq!(one(s, "SELECT g()"), "2");
    });
    child.kill().unwrap();
    child.wait().unwrap();
}
