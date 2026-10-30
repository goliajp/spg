//! 9.2.0 — a scalar subquery reading the row around it takes that row's
//! column type, as on PostgreSQL 18.6: `(select v) + 1` over `t(v int)` is
//! an integer. SPG typed the subquery in its own empty scope, where `v` is
//! unknown, as text: the arithmetic was refused with `operator does not
//! exist: text + integer` and the column was announced as text.

use crate::common;
use crate::e2e_array_type_oids_v7400::column_type_oids;
use crate::e2e_declared_types_binary_900::describe_oid;
use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn a_subquery_reading_the_outer_row_takes_its_column_type() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = common::ChildGuard(child);
    ok(&mut s, "create table t(k int, v int)");
    ok(&mut s, "create table one(x int)");
    ok(&mut s, "insert into t values (1,10),(1,20),(2,30)");
    ok(&mut s, "insert into one values (7)");
    for (sql, want) in [
        (
            "select (select v) + (select t.v) from t order by 1",
            vec!["20", "40", "60"],
        ),
        (
            "select (select v) + 1 from t order by 1",
            vec!["11", "21", "31"],
        ),
        (
            "select 1 + (select v) from t order by 1",
            vec!["11", "21", "31"],
        ),
        (
            "select (select v) + 1.5 from t order by 1",
            vec!["11.5", "21.5", "31.5"],
        ),
        (
            "select k, (select v) * (select v) from t group by k, v order by 1, 2",
            vec!["1|100", "1|400", "2|900"],
        ),
        // beside the subquery's own FROM, in its union peers, not in its `*`
        (
            "select (select v from one) + 1 from t order by 1",
            vec!["11", "21", "31"],
        ),
        (
            "select (select null where false union select v) + 1 from t order by 1",
            vec!["11", "21", "31"],
        ),
        (
            "select (select * from one) + v from t order by 1",
            vec!["17", "27", "37"],
        ),
    ] {
        assert_eq!(ok(&mut s, sql), want, "{sql}");
    }
    assert_eq!(
        column_type_oids(&mut s, "select (select v) from t"),
        vec![23]
    );
    assert_eq!(
        column_type_oids(&mut s, "select (select v) + 1 from t"),
        vec![23]
    );
    assert_eq!(describe_oid(&mut s, "select (select v) from t"), 23);
    assert_eq!(
        describe_oid(
            &mut s,
            "select (select null where false union select v) from t"
        ),
        23
    );
    assert_eq!(
        column_type_oids(&mut s, "select (select * from one) from t"),
        vec![23]
    );
}
