//! An index over a function whose body runs a query: a SQL body with its
//! own FROM or a subquery, a PL/pgSQL one with SELECT INTO or a FOR loop
//! over a query. Each was refused at CREATE INDEX because index keys are
//! computed with no engine at hand; the body now reads the other tables
//! of the database. Expected values are PostgreSQL 18.6's, except that a
//! function reading the indexed table itself is refused: PostgreSQL keys
//! each row by the table as that row's insert left it, so its index
//! answers differently from the function it claims to hold.

use crate::e2e_drop_column_920::{err, start};
use crate::e2e_table_locks_920::{ok, q, unique_dir};

const SETUP: &[&str] = &[
    "create table u (k int, v int)",
    "insert into u values (1, 10), (2, 20), (3, 30)",
    "create function inner_f(x int) returns int language sql immutable as 'select x * 2'",
    "create function rf(x int) returns int language sql immutable as \
     'select public.inner_f(x) from (values (1)) v(y)'",
    "create function lf(x int) returns int language sql immutable as \
     'select v from public.u where k = x'",
    "create function sf(x int) returns int language sql immutable as \
     'select (select v from public.u where k = x) + 1'",
    "create function wf(x int) returns int language sql immutable as 'select public.lf(x) + 1'",
    "create function pf(x int) returns int language plpgsql immutable as \
     $$ declare r int; begin select x * 3 into r; return r; end $$",
    "create function pl(x int) returns int language plpgsql immutable as \
     $$ declare r int; s int := 0; begin select v into r from public.u where k = x; \
     for r in select k from public.u loop s := s + r; end loop; return r + s; end $$",
    "create table t (a int)",
    "insert into t values (1), (2)",
    "create index ti on t (rf(a))",
    "create index tl on t (lf(a))",
    "create index ts on t (sf(a))",
    "create index tp on t (pf(a))",
    "create index tq on t (pl(a))",
    "insert into t values (3)",
    "create table w (a int)",
    "insert into w values (1), (2)",
    "create index ww on w (wf(a))",
    "insert into w values (3)",
];

const READS: &[(&str, &[&str])] = &[
    ("select a from t where rf(a) = 6", &["3"]),
    ("select a from t where lf(a) = 30", &["3"]),
    ("select a from t where sf(a) = 21", &["2"]),
    ("select a from w where wf(a) = 31", &["3"]),
    ("select a from t where pf(a) = 9", &["3"]),
    (
        "select a, pl(a) from t where pl(a) = 9 order by a",
        &["1|9", "2|9", "3|9"],
    ),
];

#[test]
fn an_index_function_may_run_queries() {
    let dir = unique_dir();
    {
        let (child, mut s) = start(&dir);
        let _guard = crate::common::ChildGuard(child);
        for sql in SETUP {
            ok(&mut s, sql);
        }
        ok(&mut s, "set enable_seqscan = off");
        for (sql, want) in READS {
            assert_eq!(q(&mut s, sql).unwrap(), *want, "{sql}");
        }
    }
    // the keys are computed again when the database opens
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    ok(&mut s, "set enable_seqscan = off");
    for (sql, want) in READS {
        assert_eq!(q(&mut s, sql).unwrap(), *want, "{sql}");
    }
    ok(
        &mut s,
        "create function cf(x int) returns bigint language sql immutable as \
         'select count(*) from public.t'",
    );
    let e = err(&mut s, "create index tc on t (cf(a))");
    assert_eq!(
        e,
        "0A000 cannot index \"t\" on cf(), which reads the table being indexed"
    );
    ok(&mut s, "insert into t values (4)");
    assert_eq!(
        q(&mut s, "select a from t where lf(a) is null").unwrap(),
        ["4"]
    );
    assert_eq!(
        q(&mut s, "select a from t where pf(a) = 12").unwrap(),
        ["4"]
    );
}
