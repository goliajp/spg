//! 9.2.0 — DROP VIEW … CASCADE takes the SQL-standard routines whose
//! bodies read the views, and the routines calling those, and a restart,
//! from the log and from a checkpoint, leaves the same catalog. Expected values are PostgreSQL 18.6's.

use crate::e2e_drop_column_920::{across_restarts, one, start};
use crate::e2e_table_locks_920::{err_detail, ok, unique_dir};

const PROCS: &str = "SELECT string_agg(proname, ',' ORDER BY proname) FROM pg_proc \
                     WHERE proname IN ('f1','f2','f3','r1','r2','g')";
const RELS: &str = "SELECT string_agg(relname, ',' ORDER BY relname) FROM pg_class \
                    WHERE relname IN ('v1','v2','v3','keep','t')";

#[test]
fn a_view_drop_takes_the_routines_reading_it_across_restarts() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    for sql in [
        "CREATE TABLE t (a int)",
        "CREATE VIEW v1 AS SELECT a FROM t",
        "CREATE VIEW v2 AS SELECT a FROM t",
        "CREATE VIEW v3 AS SELECT a FROM v1",
        "CREATE VIEW keep AS SELECT a FROM t",
        "CREATE FUNCTION f1(x v1) RETURNS int LANGUAGE sql RETURN x.a",
        "CREATE FUNCTION f2() RETURNS bigint LANGUAGE sql \
         BEGIN ATOMIC SELECT count(*) FROM public.v2; END",
        "CREATE FUNCTION f3() RETURNS bigint LANGUAGE sql BEGIN ATOMIC SELECT f2(); END",
        "CREATE FUNCTION r1() RETURNS bigint LANGUAGE sql \
         BEGIN ATOMIC SELECT count(*) FROM public.v1; END",
        "CREATE FUNCTION r2() RETURNS bigint LANGUAGE sql \
         BEGIN ATOMIC SELECT count(*) FROM public.keep; END",
        "CREATE FUNCTION g() RETURNS int LANGUAGE sql BEGIN ATOMIC SELECT 1; END",
    ] {
        ok(&mut s, sql);
    }
    let (head, _) = err_detail(&mut s, "DROP VIEW v1, v2");
    assert_eq!(
        head,
        "2BP01 cannot drop desired object(s) because other objects depend on them"
    );
    ok(&mut s, "DROP VIEW v1, v2 CASCADE");
    let mut child = across_restarts(&dir, child, |s| {
        assert_eq!(one(s, PROCS), "g,r2");
        assert_eq!(one(s, RELS), "keep,t");
        assert_eq!(one(s, "SELECT r2()"), "0");
    });
    child.kill().unwrap();
    child.wait().unwrap();
}
