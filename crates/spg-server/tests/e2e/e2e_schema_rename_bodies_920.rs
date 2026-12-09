//! A SQL-standard body (`RETURN …`, `BEGIN ATOMIC … END`) follows `ALTER
//! SCHEMA … RENAME TO` as PostgreSQL 18.6 does, which keeps its names as
//! oids: a call, a table read or written (a data-modifying WITH query's
//! target and a MERGE's included), a cast, a column qualified by its
//! schema, a function in FROM, an operator, and a constant naming a
//! sequence, relation, routine or text search configuration. Each used to
//! keep the old schema, so the call failed with 42P01, 3F000 or 42883.
//! Operators move with their schema. Expected values are PostgreSQL 18.6's;
//! each is read again after a kill, and after a checkpoint and a kill.

use crate::e2e_drop_column_920::{across_restarts, err, one, start};
use crate::e2e_table_locks_920::{ok, unique_dir};
use std::net::TcpStream;

fn run(s: &mut TcpStream, sqls: &[&str]) {
    for sql in sqls {
        ok(s, sql);
    }
}

fn expect(s: &mut TcpStream, cases: &[(&str, &str)]) {
    for (sql, want) in cases {
        assert_eq!(one(s, sql), *want, "{sql}");
    }
}

const READS: [&str; 22] = [
    "create schema a",
    "create table a.t (v int primary key, w int)",
    "insert into a.t values (1, 0), (2, 0), (3, 0)",
    "create function a.dbl(int) returns int language sql immutable return $1 * 2",
    "create domain a.pos as int check (value > 0)",
    "create type a.e as enum ('x', 'y')",
    "create sequence a.sq",
    "create text search configuration a.cfg (copy = pg_catalog.english)",
    "create function a.gen(n int) returns setof int language sql begin atomic select generate_series(1, n); end",
    "create function public.f1(x int) returns int language sql return a.dbl(x) + 1",
    "create function public.f2(x int) returns bigint language sql begin atomic select count(*) from a.t where v >= x; end",
    "create function public.f3(x int) returns int language sql return x::a.pos",
    "create function public.f4() returns text language sql return ('y'::a.e)::text || array_length(array['x']::a.e[], 1)",
    "create function public.f5() returns bigint language sql return nextval('a.sq')",
    "create function public.f6() returns text language sql return 'a.t'::regclass::text || ' ' || 'a.dbl'::regproc::text",
    "create function public.f7() returns text language sql return to_tsvector('a.cfg', 'running dogs')::text",
    "create function public.f8() returns bigint language sql return (select sum(g) from a.gen(4) g)",
    "create function public.f9() returns int language sql begin atomic select a.dbl(v) from a.t where a.t.v = 3; end",
    "create schema \"Mx\"",
    "create table \"Mx\".t (v int)",
    "insert into \"Mx\".t values (8)",
    "create function public.f10() returns int language sql return (select v from \"Mx\".t)",
];

const READ_BACK: [(&str, &str); 10] = [
    ("select public.f1(5)", "11"),
    ("select public.f2(2)", "2"),
    ("select public.f3(4)", "4"),
    ("select public.f4()", "y1"),
    ("select public.f5() > 0", "t"),
    ("select public.f6()", "a2.t a2.dbl"),
    ("select public.f7()", "'dog':2 'run':1"),
    ("select public.f8()", "10"),
    ("select public.f9()", "6"),
    ("select public.f10()", "8"),
];

#[test]
fn a_standard_body_follows_its_names_into_a_renamed_schema() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    run(&mut s, &READS);
    run(
        &mut s,
        &[
            "alter schema a rename to a2",
            "alter schema \"Mx\" rename to \"My\"",
        ],
    );
    let e = err(&mut s, "select public.f3(-1)");
    assert!(
        e.starts_with("23514 value for domain a2.pos violates"),
        "{e}"
    );
    let child = across_restarts(&dir, child, |s| {
        expect(s, &READ_BACK);
        // pg_dump reads and restores under an empty path
        ok(s, "set search_path = ''");
        expect(s, &READ_BACK);
        ok(s, "reset search_path");
    });
    let _guard = crate::common::ChildGuard(child);
}

const WRITES: [&str; 10] = [
    "create schema w",
    "create table w.t (k int primary key, v int)",
    "create table w.log (m text)",
    "create table w.src (k int)",
    "insert into w.src values (2)",
    "create procedure public.p1(x int) language sql begin atomic with i as (insert into w.t values (x, 0) returning k) insert into w.log select 'got ' || k from i; end",
    "create procedure public.p2(x int) language sql begin atomic merge into w.t using (select x as k) s on w.t.k = s.k when matched then update set v = w.t.v + 1 when not matched then insert values (s.k, 0); end",
    "create procedure public.p3() language sql begin atomic with u as (update w.t set v = 7 from w.src s where s.k = w.t.k returning w.t.k) delete from w.log where m = 'got ' || (select k from u); end",
    "create table public.r (x int)",
    "create rule rr as on insert to public.r do also with i as (insert into w.log values ('rule') returning m) select m from i",
];

#[test]
fn a_data_modifying_with_query_follows_its_target_into_a_renamed_schema() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    run(&mut s, &WRITES);
    ok(&mut s, "alter schema w rename to w2");
    run(
        &mut s,
        &[
            "call public.p1(1)",
            "call public.p1(2)",
            "call public.p2(1)",
            "call public.p2(5)",
            "call public.p3()",
            "insert into public.r values (1)",
        ],
    );
    let child = across_restarts(&dir, child, |s| {
        expect(
            s,
            &[
                (
                    "select string_agg(k || ':' || v, ',' order by k) from w2.t",
                    "1:1,2:7,5:0",
                ),
                (
                    "select string_agg(m, ',' order by m) from w2.log",
                    "got 1,rule",
                ),
            ],
        );
    });
    let _guard = crate::common::ChildGuard(child);
}

#[test]
fn a_body_follows_a_schema_renamed_to_a_dotted_name_once() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    run(
        &mut s,
        &[
            "create schema s",
            "create function s.f(int) returns int language sql immutable return $1 + 100",
            "create table s.t (v int)",
            "create sequence s.sq",
            "create function public.g(x int) returns int language sql begin atomic select s.f(x); end",
            "create procedure public.p(x int) language sql begin atomic with i as (insert into s.t values (x) returning v) insert into s.t select v + nextval('s.sq') from i; end",
            "alter schema s rename to \"s.y\"",
            "call public.p(10)",
        ],
    );
    expect(
        &mut s,
        &[
            ("select public.g(1)", "101"),
            (
                "select string_agg(v::text, ',' order by v) from \"s.y\".t",
                "10,11",
            ),
        ],
    );
}

#[test]
fn operators_move_with_their_schema() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    run(
        &mut s,
        &[
            "create schema o",
            "create type o.m as (v int)",
            "create function o.addm(o.m, o.m) returns o.m language sql immutable return row(($1).v + ($2).v)::o.m",
            "create function o.ltm(o.m, o.m) returns boolean language sql immutable return ($1).v < ($2).v",
            "create function o.gtm(o.m, o.m) returns boolean language sql immutable return ($1).v > ($2).v",
            "create operator o.+ (leftarg = o.m, rightarg = o.m, function = o.addm)",
            "create operator o.<< (leftarg = o.m, rightarg = o.m, function = o.ltm, commutator = operator(o.>>))",
            "create operator o.>> (leftarg = o.m, rightarg = o.m, function = o.gtm, commutator = operator(o.<<))",
            "create function o.plus3(int, int) returns int language sql immutable return $1 + $2 + 3",
            "create operator o.### (leftarg = int, rightarg = int, function = o.plus3)",
            "create view public.v as select 1 operator(o.###) 2 as r",
            "create table public.c (x int check (x operator(o.###) 0 > 3))",
            "create function public.f(int) returns int language sql return ((row($1)::o.m) operator(o.+) row(10)::o.m).v",
            "create function public.lt(int, int) returns boolean language sql return row($1)::o.m operator(o.<<) row($2)::o.m",
            "alter schema o rename to o2",
        ],
    );
    let e = err(&mut s, "insert into public.c values (0)");
    assert!(e.starts_with("23514 new row for relation \"c\""), "{e}");
    let child = across_restarts(&dir, child, |s| {
        expect(
            s,
            &[
                (
                    "select string_agg(oprname || ' ' || oprcode::text || ' ' || oprcom::regoperator::text, ',' order by oprname) \
                     from pg_operator where oprnamespace = 'o2'::regnamespace and oprname <> '###'",
                    "+ o2.addm 0,<< o2.ltm o2.>>(o2.m,o2.m),>> o2.gtm o2.<<(o2.m,o2.m)",
                ),
                ("select 1 operator(o2.###) 2", "6"),
                ("select r from public.v", "6"),
                ("select public.f(5)", "15"),
                (
                    "select public.lt(1, 2)::text || public.lt(3, 2)::text",
                    "truefalse",
                ),
            ],
        );
    });
    let _guard = crate::common::ChildGuard(child);
}

const DOTTED: [&str; 10] = [
    "create schema s",
    "create table public.t (v int)",
    "insert into public.t values (4)",
    "create table public.\"s.x\" (v int)",
    "insert into public.\"s.x\" values (7)",
    "create function public.\"s.f\"() returns int language sql return 9",
    "create function public.d1() returns int language sql begin atomic select \"s.x\".v from public.t \"s.x\"; end",
    "create function public.d2() returns int language sql begin atomic select v from public.\"s.x\"; end",
    "create function public.d3() returns int language sql return public.\"s.f\"()",
    "create function public.d4() returns int language sql begin atomic select \"s.x\".v from \"s.x\"; end",
];

#[test]
fn a_quoted_name_with_a_dot_is_not_in_the_renamed_schema() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    run(&mut s, &DOTTED);
    ok(&mut s, "alter schema s rename to s2");
    let child = across_restarts(&dir, child, |s| {
        let cases = [
            ("select public.d1()", "4"),
            ("select public.d2()", "7"),
            ("select public.d3()", "9"),
        ];
        expect(s, &cases);
        expect(s, &[("select public.d4()", "7")]);
        ok(s, "set search_path = ''");
        expect(s, &cases);
        ok(s, "reset search_path");
    });
    let _guard = crate::common::ChildGuard(child);
}

const REG_ARGS: [&str; 9] = [
    "create schema r",
    "create sequence r.sq",
    "select setval('r.sq', 41)",
    "create type r.m as (a int)",
    "create function r.f(int) returns int language sql return $1",
    "create function r.g(r.m) returns int language sql return 1",
    "create function public.q1() returns bigint language sql return pg_sequence_last_value('r.sq')",
    "create function public.q2() returns text language sql return 'r.f(int)'::regprocedure::text",
    "create function public.q3() returns text language sql return 'r.g(r.m)'::regprocedure::text",
];

#[test]
fn a_constant_read_as_a_reg_type_argument_follows_a_renamed_schema() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    run(&mut s, &REG_ARGS);
    ok(&mut s, "alter schema r rename to r2");
    let child = across_restarts(&dir, child, |s| {
        let cases = [
            ("select public.q1()", "41"),
            ("select public.q2()", "r2.f(integer)"),
            ("select public.q3()", "r2.g(r2.m)"),
        ];
        expect(s, &cases);
        ok(s, "set search_path = ''");
        expect(s, &cases);
        ok(s, "reset search_path");
    });
    let _guard = crate::common::ChildGuard(child);
}

const VIEWS: [&str; 7] = [
    "create schema v",
    "create table v.t (a int)",
    "create function v.gen(n int) returns setof int language sql begin atomic select generate_series(1, n); end",
    "create function v.one() returns int language sql return 1",
    "create view public.w1 as select 'v.t'::regclass::text as r",
    "create view public.w2 as select count(*) as c from v.gen(3) g",
    "create view public.w3 as select 'v.one'::regproc::text as r",
];

#[test]
fn a_view_follows_its_constants_and_from_functions_into_a_renamed_schema() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    run(&mut s, &VIEWS);
    ok(&mut s, "alter schema v rename to v2");
    let child = across_restarts(&dir, child, |s| {
        let cases = [
            ("select r from public.w1", "v2.t"),
            ("select c from public.w2", "3"),
            ("select r from public.w3", "v2.one"),
        ];
        expect(s, &cases);
        ok(s, "set search_path = ''");
        expect(s, &cases);
        ok(s, "reset search_path");
    });
    let _guard = crate::common::ChildGuard(child);
}
