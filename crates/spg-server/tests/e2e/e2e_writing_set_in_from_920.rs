//! A set-returning function that writes, called in FROM: PostgreSQL 18.6
//! runs it once and reads the rows it returned, a SQL body's last
//! statement's (`insert … returning v * 10`) or what a PL/pgSQL body's
//! RETURN NEXT and RETURN QUERY gave. SPG refused both, "a set-returning
//! body must be a SELECT" and "a plpgsql function body that writes … cannot
//! be called from an expression". Expected values are PostgreSQL 18.6's.

use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn a_set_returning_function_that_writes_runs_in_from() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let guard = crate::common::ChildGuard(child);
    for sql in [
        "create table u (v int)",
        "create function sf(n int) returns setof int language sql as \
         'insert into u select generate_series(1, n) returning v * 10'",
        "create function st(n int) returns table (a int, b text) language sql as \
         $$insert into u values (n) returning v, 'x' || v$$",
        "create function ps(n int) returns setof int language plpgsql as \
         $$ begin insert into u values (n); return next n; return next n + 1; end $$",
        "create function pq(n int) returns setof int language plpgsql as \
         $$ begin return query insert into u values (n), (n + 1) returning v * 100; end $$",
    ] {
        ok(&mut s, sql);
    }
    for (sql, want) in [
        ("select * from sf(2) order by 1", &["10", "20"][..]),
        ("select x from sf(1) x", &["10"]),
        ("select * from st(5)", &["5|x5"]),
        ("select * from ps(3) order by 1", &["3", "4"]),
        ("select * from pq(7) order by 1", &["700", "800"]),
        ("select count(*), sum(v) from u", &["7|27"]),
    ] {
        assert_eq!(ok(&mut s, sql), want, "{sql}");
    }
    // a crash: the rows it wrote were logged
    drop(s);
    drop(guard);
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    let all = "select string_agg(v::text, ',' order by v) from u";
    assert_eq!(ok(&mut s, all), ["1,1,2,3,5,7,8"], "after a crash");
}

/// Called in a SELECT's list, it is the rows it returned, as on PostgreSQL
/// 18.6; SPG refused it ("function sf writes …").
#[test]
fn and_in_a_list() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    for sql in [
        "create table u (v int)",
        "create table t (k int)",
        "insert into t values (1), (2)",
        "create function sf(n int) returns setof int language sql as \
         'insert into u select generate_series(1, n) returning v * 10'",
        "create function ps(n int) returns setof int language plpgsql as \
         $$ begin insert into u values (n); return next n; return next n + 1; end $$",
    ] {
        ok(&mut s, sql);
    }
    for (sql, want) in [
        ("select sf(2)", &["10", "20"][..]),
        ("select ps(3)", &["3", "4"]),
        ("select sf(0)", &[]),
        ("select sf(k) from t", &["10", "10", "20"]),
        ("select ps(k) from t", &["1", "2", "2", "3"]),
        ("select count(*), sum(v) from u", &["8|13"]),
    ] {
        assert_eq!(ok(&mut s, sql), want, "{sql}");
    }
}

/// A `TABLE (…)` function that writes, in a list: its rows as records, and
/// a field of them, as on PostgreSQL 18.6.
#[test]
fn and_as_records_in_a_list() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    for sql in [
        "create table u (v int)",
        "create table t (k int)",
        "insert into t values (1), (2)",
        "create function st(n int) returns table (a int, b text) language sql as \
         $$insert into u values (n) returning v, 'x' || v$$",
        "create function sz(n int) returns table (a int, b text) language sql as \
         $$insert into u select v from u where false returning v, 'x'$$",
    ] {
        ok(&mut s, sql);
    }
    for (sql, want) in [
        ("select st(5)", &["(5,x5)"][..]),
        ("select (st(6)).b", &["x6"]),
        ("select sz(1)", &[]),
        ("select st(k) from t", &["(1,x1)", "(2,x2)"]),
        ("select count(*), sum(v) from u", &["4|14"]),
    ] {
        assert_eq!(ok(&mut s, sql), want, "{sql}");
    }
}
