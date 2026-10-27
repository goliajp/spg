//! 9.2.0 — CREATE INDEX and CREATE or REFRESH MATERIALIZED VIEW run the
//! functions they call with an empty search path, as PostgreSQL 18.6 runs
//! them under `pg_catalog, pg_temp`: a name a function body leaves
//! unqualified is not found there, while INSERT and a generated column use
//! the session's path. SPG resolved every body on the session's path.

use crate::common;
use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::{err_detail, ok, unique_dir};

#[test]
fn a_maintenance_operation_s_functions_resolve_on_an_empty_path() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = common::ChildGuard(child);
    for sql in [
        "create function inner_f(x int) returns int language sql immutable as 'select x + 1'",
        "create function rr(x int) returns int language sql immutable as 'select inner_f(x)'",
        "create function rq(x int) returns int language sql immutable \
         as 'select public.inner_f(x)'",
        "create function rp(x int) returns int language plpgsql immutable \
         as 'begin return inner_f(x); end'",
        "create function rp2(x int) returns int language plpgsql immutable \
         as 'declare y int; begin y := inner_f(x); return y; end'",
        "create table t (a int)",
        "insert into t values (1), (2)",
    ] {
        ok(&mut s, sql);
    }
    let missing = "42883 function inner_f(integer) does not exist";
    for sql in [
        "create index ti on t (rr(a))",
        "create index tp on t (rp(a))",
        "create index tp2 on t (rp2(a))",
        "create materialized view mv as select rr(a) as r from t",
    ] {
        assert_eq!(err_detail(&mut s, sql).0, missing, "{sql}");
    }
    assert_eq!(
        ok(
            &mut s,
            "select count(*) from pg_indexes where indexname in ('ti', 'tp')"
        ),
        ["0"]
    );
    // a body that names its schema, and a statement that is no maintenance
    ok(&mut s, "create index tq on t (rq(a))");
    ok(
        &mut s,
        "create materialized view mq as select rq(a) as r from t",
    );
    ok(&mut s, "insert into t values (3)");
    ok(&mut s, "refresh materialized view mq");
    assert_eq!(ok(&mut s, "select r from mq order by r"), ["2", "3", "4"]);
    assert_eq!(
        ok(&mut s, "select rr(a) from t order by 1"),
        ["2", "3", "4"]
    );
    ok(
        &mut s,
        "create table u (a int, b int generated always as (rr(a)) stored)",
    );
    ok(&mut s, "insert into u (a) values (5)");
    assert_eq!(ok(&mut s, "select a, b from u"), ["5|6"]);
    // a body that loses its schema refreshes no more (over a table with no
    // index on the call), and one with a FROM of its own resolves there too
    ok(&mut s, "create table t3 (a int)");
    ok(&mut s, "insert into t3 values (1)");
    ok(
        &mut s,
        "create materialized view m3 as select rq(a) as r from t3",
    );
    ok(
        &mut s,
        "create or replace function rq(x int) returns int language sql immutable \
         as 'select inner_f(x)'",
    );
    assert_eq!(
        err_detail(&mut s, "refresh materialized view m3").0,
        missing
    );
    ok(
        &mut s,
        "create function rf(x int) returns int language sql immutable \
         as 'select inner_f(x) from (values (1)) v(y)'",
    );
    assert_eq!(
        err_detail(&mut s, "create materialized view mf as select rf(a) from t").0,
        missing
    );
    assert_eq!(ok(&mut s, "select rf(1)"), ["2"]);
}
