//! Every write that changes a materialized view's base table reaches the
//! view's next REFRESH, and only writes that commit do. Answers are
//! PostgreSQL 18.6's.

use crate::harness_920::check;

#[test]
fn a_self_join_refreshes_from_both_sides() {
    check(SELF_JOIN);
}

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
