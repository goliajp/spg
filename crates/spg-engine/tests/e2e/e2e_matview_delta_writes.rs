//! Every write that changes a materialized view's base table reaches the
//! view's next REFRESH, and only writes that commit do. Answers are
//! PostgreSQL 18.6's.

use crate::harness_920::check;

#[test]
fn a_self_join_refreshes_from_both_sides() {
    check(SELF_JOIN);
}

#[test]
fn a_view_over_a_view_sees_its_refresh() {
    check(VIEW_OVER_VIEW);
}

const VIEW_OVER_VIEW: &[(&str, &str)] = &[
    ("create table t (a int)", "CREATE TABLE"),
    ("insert into t values (1)", "INSERT 0 1"),
    ("create materialized view m1 as select a from t", "SELECT 1"),
    (
        "create materialized view m2 as select a from m1",
        "SELECT 1",
    ),
    ("refresh materialized view m2", "REFRESH MATERIALIZED VIEW"),
    ("insert into t values (2)", "INSERT 0 1"),
    ("refresh materialized view m1", "REFRESH MATERIALIZED VIEW"),
    ("refresh materialized view m2", "REFRESH MATERIALIZED VIEW"),
    ("select string_agg(a::text, ',' order by a) from m2", "1,2"),
    ("insert into t values (3)", "INSERT 0 1"),
    ("refresh materialized view m1", "REFRESH MATERIALIZED VIEW"),
    ("refresh materialized view m2", "REFRESH MATERIALIZED VIEW"),
    (
        "select string_agg(a::text, ',' order by a) from m2",
        "1,2,3",
    ),
];

const SELF_JOIN: &[(&str, &str)] = &[
    ("create table j (a int)", "CREATE TABLE"),
    ("insert into j values (1), (1)", "INSERT 0 2"),
    (
        "create materialized view mj as select x.a from j x join j y on x.a = y.a",
        "SELECT 4",
    ),
    ("refresh materialized view mj", "REFRESH MATERIALIZED VIEW"),
    ("select count(*) from mj", "4"),
    ("insert into j values (1)", "INSERT 0 1"),
    ("refresh materialized view mj", "REFRESH MATERIALIZED VIEW"),
    ("select count(*) from mj", "9"),
];
