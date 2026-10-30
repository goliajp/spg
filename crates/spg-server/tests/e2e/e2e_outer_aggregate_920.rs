//! 9.2.0 — an aggregate a subquery computes over the grouped query's
//! columns alone belongs to the grouped query, as on PostgreSQL 18.6:
//! `select k, (select sum(v)) from t group by k` sums each group of `t`.
//! SPG refused it with 42803 `subquery uses ungrouped column`, and one in
//! the subquery's WHERE with `aggregate functions are not allowed in WHERE`.

use crate::common;
use crate::e2e_drop_column_920::start;
use crate::e2e_error_position_900::refused;
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn a_subquerys_aggregate_of_outer_columns_is_the_outer_querys() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = common::ChildGuard(child);
    ok(&mut s, "create table t(k int, v int)");
    ok(&mut s, "create table u(a int, v int)");
    ok(&mut s, "insert into t values (1,10),(1,20),(2,30)");
    ok(&mut s, "insert into u values (10,1),(30,2)");
    for (sql, want) in [
        (
            "select k, (select sum(v)) from t group by k order by 1",
            vec!["1|30", "2|30"],
        ),
        (
            "select k, (select count(t.v)) from t group by k order by 1",
            vec!["1|2", "2|1"],
        ),
        (
            "select k, (select max(t.v) from u limit 1) from t group by k order by 1",
            vec!["1|20", "2|30"],
        ),
        (
            "select k, (select max(t.v) + a from u order by a limit 1) from t group by k order by 1",
            vec!["1|30", "2|40"],
        ),
        (
            "select k, (select sum(t.v)) + 1 from t group by k order by 1",
            vec!["1|31", "2|31"],
        ),
        (
            "select k from t group by k having (select max(t.v)) > 15 order by 1",
            vec!["1", "2"],
        ),
        (
            "select k, (select (select max(t.v))) from t group by k order by 1",
            vec!["1|20", "2|30"],
        ),
        (
            "select k, (select string_agg(t.v::text, ',' order by t.v desc)) from t \
             group by k order by 1",
            vec!["1|20,10", "2|30"],
        ),
        (
            "select k, (select sum(t.v + (select 1))) from t group by k order by 1",
            vec!["1|32", "2|31"],
        ),
        (
            "select (select max(t.v)) + 1, count(*) from t",
            vec!["31|3"],
        ),
        // in the subquery's WHERE
        (
            "select k, exists (select 1 from u where u.a = max(t.v)) from t group by k order by 1",
            vec!["1|f", "2|t"],
        ),
        (
            "select k, (select count(*) from u where u.v < count(t.v)) from t group by k order by 1",
            vec!["1|1", "2|0"],
        ),
        (
            "select k, (select count(*) from u where exists (select 1 where u.a = max(t.v))) \
             from t group by k order by 1",
            vec!["1|0", "2|1"],
        ),
        // a column the subquery's own FROM supplies keeps it the subquery's
        (
            "select k, (select sum(v) from u) from t group by k order by 1",
            vec!["1|3", "2|3"],
        ),
    ] {
        assert_eq!(ok(&mut s, sql), want, "{sql}");
    }
    let (code, msg, position) = refused(
        &mut s,
        "select k, (select max(t.v + u.a) from u) from t group by k order by 1",
    );
    assert_eq!(code, "42803");
    assert_eq!(
        msg,
        "subquery uses ungrouped column \"t.v\" from outer query"
    );
    assert_eq!(position, Some("23".to_string()));
    let (code, msg, position) = refused(&mut s, "select a from u where a > sum(a)");
    assert_eq!(code, "42803");
    assert_eq!(msg, "aggregate functions are not allowed in WHERE");
    assert_eq!(position, Some("27".to_string()));
}
