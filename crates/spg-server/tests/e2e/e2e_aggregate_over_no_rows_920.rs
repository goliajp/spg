//! 9.2.0 — an aggregate with a scalar subquery in its select list answers
//! one row when no input row survives, as on PostgreSQL 18.6: `select
//! count(*), (select 1) from t where false` is `0|1`. SPG streamed the
//! shape row by row and answered nothing; with rows the first one failed
//! inside the stream and the statement ran again the ordinary way.

use crate::common;
use crate::e2e_drop_column_920::start;
use crate::e2e_error_position_900::refused;
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn an_aggregate_with_a_subquery_answers_a_row_over_no_rows() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = common::ChildGuard(child);
    ok(&mut s, "create table t(k int, v int)");
    ok(&mut s, "create table e(k int)");
    ok(&mut s, "insert into t values (1,10),(1,20),(2,30)");
    for (sql, want) in [
        (
            "select count(*), (select 1) from t where false",
            vec!["0|1"],
        ),
        (
            "select count(*), (select 1) from t where k > 5",
            vec!["0|1"],
        ),
        ("select count(*), (select 1) from e", vec!["0|1"]),
        ("select count(*) + (select 1) from t where false", vec!["1"]),
        (
            "select sum(v), (select max(k) from t) from t where false",
            vec!["NULL|2"],
        ),
        (
            "select count(*), (select count(*) from t where k = 9) from t where false",
            vec!["0|0"],
        ),
        ("select count(*), (select 1) from t", vec!["3|1"]),
        // without an aggregate there is still no row
        ("select k, (select 1) from t where false", vec![]),
    ] {
        assert_eq!(ok(&mut s, sql), want, "{sql}");
    }
    // the grouping check runs over no rows too
    let (code, msg, position) = refused(&mut s, "select sum(v), (select v) from t where false");
    assert_eq!(code, "42803");
    assert_eq!(
        msg,
        "subquery uses ungrouped column \"t.v\" from outer query"
    );
    assert_eq!(position, Some("24".to_string()));
}
