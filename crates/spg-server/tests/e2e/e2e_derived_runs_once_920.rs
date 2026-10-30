//! 9.2.0 — a derived table joined to the right of another FROM item that
//! reads nothing of it runs once, as on PostgreSQL 18.6: a volatile call in
//! it is one value for every row. SPG ran one with no FROM of its own, or
//! a FROM a WITH clause supplies, once per left row, so `select count(distinct
//! x.r) from t, (select random() r) x` counted a value per row of `t`, and a
//! WITH body took time linear in the left side.

use crate::common;
use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn a_joined_derived_table_reading_nothing_left_runs_once() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = common::ChildGuard(child);
    ok(&mut s, "create table t(k int)");
    ok(&mut s, "insert into t values (1),(2),(3),(4),(5)");
    ok(&mut s, "create sequence s");
    for (sql, want) in [
        (
            "select count(distinct x.n) from t, (select nextval('s') n) x",
            vec!["1"],
        ),
        ("select currval('s')", vec!["1"]),
        (
            "select count(distinct x.r) from t, lateral (select random() r) x",
            vec!["1"],
        ),
        (
            "select count(distinct x.r) from t left join (select random() r) x on true",
            vec!["1"],
        ),
        (
            "select count(distinct x.r) from t, (values (random())) x(r)",
            vec!["1"],
        ),
        (
            "select count(distinct x.r) from t, (select random() r union all select 2) x \
             where x.r < 1",
            vec!["1"],
        ),
        (
            "select count(distinct x.r) from t, \
             (with w as (select random() r) select r from w) x",
            vec!["1"],
        ),
        // a function's value read whole, run once
        (
            "select k, x from t, lower('AB') x where k < 3 order by 1",
            vec!["1|ab", "2|ab"],
        ),
        // one reading the left still runs per row
        (
            "select count(distinct x.r) from t, lateral (select random() + k * 0 r) x",
            vec!["5"],
        ),
        (
            "select k, x.z from t, lateral (with w as (select k) select w.k * 10 z from w) x \
             where k < 3 order by 1",
            vec!["1|10", "2|20"],
        ),
    ] {
        assert_eq!(ok(&mut s, sql), want, "{sql}");
    }
}

/// A sequence function called in FROM draws as it does in the select list.
/// SPG failed with `nextval() requires a sequence resolver`.
#[test]
fn a_sequence_function_in_from_draws() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = common::ChildGuard(child);
    ok(&mut s, "create table t(k int)");
    ok(&mut s, "insert into t select g from generate_series(1,5) g");
    ok(&mut s, "create sequence s");
    ok(&mut s, "create sequence s2");
    for n in ["s3", "s4", "s5"] {
        ok(&mut s, &format!("create sequence {n}"));
    }
    for (sql, want) in [
        (
            "select count(distinct x.n) from t, nextval('s') x(n)",
            vec!["1"],
        ),
        ("select currval('s')", vec!["1"]),
        ("select * from nextval('s') n", vec!["2"]),
        (
            "select k, (select n from nextval('s2') n) from t order by 1",
            vec!["1|1", "2|1", "3|1", "4|1", "5|1"],
        ),
        ("select currval('s2')", vec!["1"]),
        ("select * from currval('s') c", vec!["2"]),
        ("select * from setval('s', 100) v", vec!["100"]),
        ("select nextval('s')", vec!["101"]),
        // in a WITH query, a LATERAL subquery and a UNION branch
        (
            "with w as (select n from nextval('s3') n) select * from w",
            vec!["1"],
        ),
        (
            "select k, x.n from t, lateral (select n from nextval('s4') n) x order by 1",
            vec!["1|1", "2|1", "3|1", "4|1", "5|1"],
        ),
        (
            "select 0 union all select * from nextval('s5') n order by 1",
            vec!["0", "1"],
        ),
    ] {
        assert_eq!(ok(&mut s, sql), want, "{sql}");
    }
}
