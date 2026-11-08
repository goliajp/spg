//! 9.2.0 — an error inside `ARRAY(subquery)` points into the subquery as
//! written: the parser rebuilt it from its printed text, so the cursor
//! landed on that text's offsets, a few characters past the name. And a
//! subquery naming an unknown column in a statement without FROM raises
//! 42703, where SPG reported an internal resolver error.
//! Positions and answers are PostgreSQL 18.6's.

use crate::common;
use crate::e2e_drop_column_920::start;
use crate::e2e_error_position_900::refused;
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn an_error_in_an_array_subquery_points_at_the_name_as_written() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = common::ChildGuard(child);
    ok(&mut s, "create table t(k int, v int)");
    ok(&mut s, "insert into t values (1, 10), (2, 20)");
    let mut wrong = Vec::new();
    for (sql, code, position) in [
        ("select k, array(select v) from t group by k", "42803", 24),
        ("select array(select nosuch from t)", "42703", 21),
        (
            "select array(select v from t where nosuch = 1)",
            "42703",
            36,
        ),
        (
            "select array(with w as (select 1 x) select y from w)",
            "42703",
            44,
        ),
        // a statement without FROM has no row to correlate with
        ("select (select nosuch from t)", "42703", 16),
        ("select 1 where exists (select nosuch from t)", "42703", 31),
        ("select 1 having 1 in (select nosuch from t)", "42703", 30),
        ("select 1 union select (select nosuch from t)", "42703", 31),
    ] {
        let (got_code, msg, got) = refused(&mut s, sql);
        if (got_code.as_str(), got.as_deref()) != (code, Some(position.to_string().as_str())) {
            wrong.push(format!("{sql}: {got_code} {got:?} {msg}"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
    for (sql, want) in [
        (
            "select array(select v from t order by v desc)",
            vec!["{20,10}"],
        ),
        // a nested statement without FROM still reads the outer row
        (
            "select k, (select (select v)) from t order by k",
            vec!["1|10", "2|20"],
        ),
        (
            "select k, (select (select t.v) where true) from t order by k",
            vec!["1|10", "2|20"],
        ),
        ("select (select (select 5))", vec!["5"]),
        (
            "select (select max(v) from t where v > (select 15))",
            vec!["20"],
        ),
    ] {
        assert_eq!(ok(&mut s, sql), want, "{sql}");
    }
}

/// With FROM, a subquery naming a column no scope supplies is refused over
/// empty tables too, where SPG read it as correlated and answered no rows;
/// names an outer scope, a system column or a whole row supply still read.
#[test]
fn a_name_no_scope_supplies_is_refused_over_no_rows() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = common::ChildGuard(child);
    ok(&mut s, "create table e(k int, v int)");
    ok(&mut s, "create table eu(a int)");
    let mut wrong = Vec::new();
    for (sql, position) in [
        ("select k, array(select nosuch from e) from e", 24),
        ("select k, (select nosuch from eu) from e", 19),
        (
            "select k from e where exists (select 1 from eu where a = nosuch)",
            58,
        ),
        ("select k, (select (select nosuch) from eu) from e", 27),
    ] {
        let (code, msg, got) = refused(&mut s, sql);
        if (code.as_str(), got.as_deref()) != ("42703", Some(position.to_string().as_str())) {
            wrong.push(format!("{sql}: {code} {got:?} {msg}"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
    for sql in [
        "select k, (select a from eu where a = v) from e",
        "select k, (select e from eu) from e",
        "select k, (select eu from eu) from e",
        "select k, (select count(*) from eu where a = e.k and ctid is not null) from e",
        "select k, (select (select v) from eu) from e",
    ] {
        assert!(ok(&mut s, sql).is_empty(), "{sql}");
    }
}
