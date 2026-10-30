//! 9.2.0 — an aggregate of the grouped query's columns read only in a
//! subquery of the aggregate's argument, or standing in a derived table or
//! WITH query of a subquery, is the grouped query's, as on PostgreSQL 18.6.

use crate::common;
use crate::e2e_drop_column_920::start;
use crate::e2e_error_position_900::refused;
use crate::e2e_table_locks_920::{ok, unique_dir};

/// An outer column read only in a subquery of the aggregate's argument, or
/// an aggregate in a derived table or WITH query of the subquery, is the
/// grouped query's too; one in the grouped query's own FROM is refused,
/// at the call, as is one in WHERE.
#[test]
fn an_aggregate_inside_a_subquerys_from_or_argument_is_the_outer_querys() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = common::ChildGuard(child);
    ok(&mut s, "create table t(k int, v int)");
    ok(&mut s, "create table u(a int, v int)");
    ok(&mut s, "insert into t values (1,10),(1,20),(2,30)");
    ok(&mut s, "insert into u values (10,1),(30,2)");
    for (sql, want) in [
        (
            "select k, (select sum((select t.v))) from t group by k order by 1",
            vec!["1|30", "2|30"],
        ),
        (
            "select k, (select count((select u.a from u where u.a = t.v))) from t \
             group by k order by 1",
            vec!["1|1", "2|1"],
        ),
        (
            "select k, (select count(*) from (select 1 x from u where u.a < max(t.v)) s) \
             from t group by k order by 1",
            vec!["1|1", "2|1"],
        ),
        (
            "select k, (select c from (select max(t.v) c) x) from t group by k order by 1",
            vec!["1|20", "2|30"],
        ),
        (
            "select k, (with w as (select a from u where a <= max(t.v)) select count(*) from w) \
             from t group by k order by 1",
            vec!["1|1", "2|2"],
        ),
        (
            "select k, (with w as (select a from u where a <= t.v) select count(*) from w) \
             from t order by 1",
            vec!["1|1", "1|1", "2|2"],
        ),
        (
            "select k, (select x.c from t t2, lateral (select max(t.v) c) x limit 1) \
             from t group by k order by 1",
            vec!["1|20", "2|30"],
        ),
        (
            "select k, (select sum((with w as (select t.v) select v from w))) from t \
             group by k order by 1",
            vec!["1|30", "2|30"],
        ),
        (
            "select k, (select sum((select x.c from (select t.v c) x))) from t \
             group by k order by 1",
            vec!["1|30", "2|30"],
        ),
        // a spliced outer column keeps naming its item
        (
            "select (select x.v from (select t.v) x) from t order by 1",
            vec!["10", "20", "30"],
        ),
    ] {
        assert_eq!(ok(&mut s, sql), want, "{sql}");
    }
    for (sql, clause, at) in [
        (
            "select k, x.c from t, lateral (select sum(u.a) c from u where u.a < sum(t.v)) x \
             group by k",
            "FROM clause of their own query level",
            "69",
        ),
        (
            "select k from t join lateral (select max(t.v) m) x on true",
            "FROM clause of their own query level",
            "38",
        ),
        (
            "select k from t, lateral (select sum((select max(u.a) from u) + t.v) c) x \
             group by k",
            "FROM clause of their own query level",
            "34",
        ),
        (
            "select a from u where (select max(t.v) from t) > 0 and max(u.v) > 0 \
             and a > (select 1 from t where t.k < max(u.a))",
            "WHERE",
            "56",
        ),
        (
            "select a from u where a > (select max(t.v) from t where t.k < max(u.a)) \
             and max(u.v) > 0",
            "WHERE",
            "63",
        ),
        (
            "select a from u where exists (select 1 from t where t.v = max(u.a))",
            "WHERE",
            "59",
        ),
        // the first written, whatever order the parts are taken in
        (
            "select a from u where (select max(u.a) + max(u.v) from t) > 0",
            "WHERE",
            "31",
        ),
        (
            "select a from u where (select max(u.v) from t) + (select max(u.a) from t) > 0",
            "WHERE",
            "31",
        ),
        (
            "select a from u where (select 1 from t, lateral (select max(u.a)) x \
             where t.k < max(u.v)) > 0",
            "WHERE",
            "57",
        ),
        (
            "select k from t, lateral (select max(t.v) + max(t.k) c) x group by k",
            "FROM clause of their own query level",
            "34",
        ),
    ] {
        let (code, msg, position) = refused(&mut s, sql);
        assert_eq!(code, "42803", "{sql}");
        assert_eq!(
            msg,
            format!("aggregate functions are not allowed in {clause}")
        );
        assert_eq!(position.as_deref(), Some(at), "{sql}");
    }
}
