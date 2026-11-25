//! 9.2.0 — a function called while a statement writes reads by its
//! volatility, as PostgreSQL 18.6 does, whose values these are: a STABLE
//! one the statement's start, a VOLATILE one what it has written so far.
//! Both read what it had written in RETURNING, and neither in a SELECT
//! over a data-modifying WITH query.

use crate::e2e_fk_internal_triggers_920::run;
use spg_engine::Engine;

#[test]
fn a_function_reads_by_its_volatility() {
    let mut e = Engine::new();
    let cases = [
        ("create table j (id int primary key, n int)", ""),
        ("insert into j values (1,10),(2,20)", ""),
        (
            "create function f() returns bigint language sql stable as 'select count(*) from j'",
            "",
        ),
        (
            "create function fv() returns bigint language sql volatile as 'select count(*) from j'",
            "",
        ),
        (
            "create function fn(i int) returns int language sql stable as 'select n from j where id = i'",
            "",
        ),
        ("insert into j values (9, 9) returning f(), fv()", "2|3"),
        ("update j set n = 5 where id = 1 returning fn(1), n", "10|5"),
        ("delete from j where id = 2 returning f(), fv()", "3|2"),
        (
            "with w as (insert into j values (10, 1) returning id) select f(), fv() from w",
            "2|3",
        ),
        (
            "create function pf() returns bigint language plpgsql stable as 'begin return (select count(*) from j); end'",
            "",
        ),
        (
            "create function pv() returns bigint language plpgsql as 'begin return (select count(*) from j); end'",
            "",
        ),
        (
            "create function nest() returns bigint language sql stable as 'select fv()'",
            "",
        ),
        (
            "insert into j values (11, 1) returning pf(), pv(), nest()",
            "3|4|4",
        ),
        (
            "with w as (delete from j where id = 11 returning id) select pf(), pv(), nest(), (select count(*) from j) from w",
            "4|3|3|4",
        ),
        (
            "with w as (update j set n = 0 where id = 1 returning n) select fn(1), w.n from w",
            "5|0",
        ),
        ("update j set n = fv() where id = 1 returning n, f()", "3|3"),
        ("select f(), fv() from j where id = 1", "3|3"),
    ];
    for (sql, want) in cases {
        assert_eq!(run(&mut e, sql), want, "{sql}");
    }
}
#[test]
fn an_unread_with_query_runs_after_the_statement() {
    let mut e = Engine::new();
    let cases = [
        ("create table src (k int)", ""),
        ("insert into src values (1),(2),(3),(4)", ""),
        (
            "create function cnt() returns bigint language sql volatile as 'select count(*) from src'",
            "",
        ),
        (
            "with c as (insert into src values (5) returning k) select cnt()",
            "4",
        ),
        (
            "with c as (insert into src values (6) returning k) select cnt() from c",
            "6",
        ),
        (
            "with c as (insert into src values (7) returning k), d as (select * from c) select cnt() from d",
            "7",
        ),
        (
            "with c as (insert into src values (8) returning k), d as (select * from c) select cnt()",
            "7",
        ),
        (
            "with c as (delete from src where k = 9 returning k) select cnt() from (values (1)) v where exists (select 1 from c)",
            "",
        ),
        (
            "with c as (insert into src values (10) returning k) insert into src select cnt() + 100",
            "",
        ),
        (
            "select * from src order by k",
            "1\n2\n3\n4\n5\n6\n7\n8\n10\n108",
        ),
        ("create table t2 (k int)", ""),
        (
            "select (select count(*) from src where k = 50), (select string_agg(k::text, ',') from t2)",
            "0|",
        ),
        (
            "with a as (insert into src values (60) returning k), b as (select k from a), c as (insert into t2 select k from b returning k) select cnt()",
            "10",
        ),
        (
            "select (select count(*) from src where k = 60), (select string_agg(k::text, ',' order by k) from t2)",
            "1|60",
        ),
    ];
    for (sql, want) in cases {
        assert_eq!(run(&mut e, sql), want, "{sql}");
    }
}
#[test]
fn a_with_query_read_first_runs_once() {
    let mut e = Engine::new();
    let cases = [
        ("create table src (k int)", ""),
        ("create table t2 (k int)", ""),
        (
            "with a as (insert into src values (70) returning k), b as (insert into t2 select k + 1 from a returning k) select count(*) from a",
            "1",
        ),
        (
            "select (select count(*) from src where k = 70), (select string_agg(k::text, ',') from t2)",
            "1|71",
        ),
    ];
    for (sql, want) in cases {
        assert_eq!(run(&mut e, sql), want, "{sql}");
    }
}
