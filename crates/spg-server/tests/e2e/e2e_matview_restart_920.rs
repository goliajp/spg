//! 9.2.0 — a materialized view kept up to date between refreshes, killed
//! with writes to its table not yet refreshed in, answers after a restart
//! what PostgreSQL 18.6 answers without one: the writes reach the next
//! REFRESH, and the table it reads is the one its body named, whatever
//! search path the REFRESH runs under, kept or recomputed.

use crate::e2e_drop_column_920::{one, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn writes_before_a_kill_reach_the_refresh_after_it() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE TABLE t (a int PRIMARY KEY, b text)",
        "INSERT INTO t VALUES (1, 'x'), (2, 'y')",
        "CREATE MATERIALIZED VIEW m AS SELECT a, b FROM t WHERE a < 100",
        "CREATE MATERIALIZED VIEW mc AS SELECT count(*) AS n, sum(a) AS s FROM t",
        "REFRESH MATERIALIZED VIEW m",
        "INSERT INTO t VALUES (3, 'z')",
        "UPDATE t SET b = 'w' WHERE a = 1",
        "DELETE FROM t WHERE a = 2",
        "BEGIN",
        "INSERT INTO t VALUES (4, 'q')",
        "COMMIT",
        "CREATE SCHEMA s",
        "CREATE TABLE s.t (a int PRIMARY KEY, b text)",
        "INSERT INTO s.t VALUES (50, 'other')",
    ] {
        ok(&mut s, sql);
    }
    let rows = "SELECT string_agg(a || ':' || b, ',' ORDER BY a) FROM public.m";
    let totals = "SELECT n || ':' || s FROM public.mc";
    child.kill().unwrap();
    child.wait().unwrap();
    let (mut child, mut s) = start(&dir);
    ok(&mut s, "SET search_path = s, public");
    ok(&mut s, "REFRESH MATERIALIZED VIEW public.m");
    assert_eq!(one(&mut s, rows), "1:w,3:z,4:q");
    ok(&mut s, "REFRESH MATERIALIZED VIEW public.mc");
    assert_eq!(one(&mut s, totals), "3:8");
    ok(&mut s, "INSERT INTO public.t VALUES (5, 'r')");
    ok(&mut s, "REFRESH MATERIALIZED VIEW public.m");
    assert_eq!(one(&mut s, rows), "1:w,3:z,4:q,5:r");
    child.kill().unwrap();
    child.wait().unwrap();
    let (mut child, mut s) = start(&dir);
    ok(&mut s, "SET search_path = s, public");
    ok(&mut s, "REFRESH MATERIALIZED VIEW public.m");
    assert_eq!(one(&mut s, rows), "1:w,3:z,4:q,5:r");
    ok(&mut s, "REFRESH MATERIALIZED VIEW public.mc");
    assert_eq!(one(&mut s, totals), "4:13");
    child.kill().unwrap();
    child.wait().unwrap();
}
