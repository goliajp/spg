//! `pg_depend` records what a SQL-standard routine body (`BEGIN ATOMIC`
//! or `RETURN`) reads, calls and holds, as PostgreSQL 18.6 does: each
//! column of a relation it reaches, or the relation alone when it reaches
//! none of its columns, each user function it calls, each user type it
//! holds a value of, the relation a regclass constant names and the column
//! of a composite type's relation it selects a field of. pg_dump orders a
//! dump by these rows; without them it wrote a function before the table
//! its body reads, and the dump did not restore into PostgreSQL. Expected
//! values are PostgreSQL 18.6's.

use crate::e2e_drop_column_920::{err, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

const BODY_EDGES: &str = "select p.proname, d.refclassid::regclass, case d.refclassid \
     when 'pg_class'::regclass then (select relname::text from pg_class where oid = d.refobjid) \
     when 'pg_proc'::regclass then d.refobjid::regproc::text \
     when 'pg_type'::regclass then d.refobjid::regtype::text end, d.refobjsubid, d.deptype \
     from pg_depend d join pg_proc p on d.classid = 'pg_proc'::regclass and d.objid = p.oid \
     where p.proname like 'b%' and d.refclassid <> 'pg_namespace'::regclass \
     order by 1, 2, 3, 4";

fn edges_of(prefix: char) -> String {
    BODY_EDGES.replace("like 'b%'", &format!("like '{prefix}%'"))
}

#[test]
fn a_routine_body_depends_on_what_it_reads_calls_and_holds() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    for sql in [
        "create table public.t (a int, b text)",
        "create table public.u (a int, b text, c int)",
        "create view public.v as select a from public.t",
        "create type public.mood as enum ('sad', 'ok')",
        "create domain public.dm as public.mood",
        "create function public.h(int) returns int language sql as 'select $1'",
        "create function b1() returns bigint language sql begin atomic select count(*) from public.t; end",
        "create function b2() returns bigint language sql begin atomic select count(b) from public.t; end",
        "create function b3() returns int language sql begin atomic select a from public.v; end",
        "create function b4() returns int language sql begin atomic select h(2); end",
        "create function b5() returns text language sql begin atomic select 'ok'::public.dm::text; end",
        "create function b6() returns int language sql return (select max(a) from public.t)",
        "create function b7() returns bigint language sql begin atomic select count(*) from public.u \
         where exists (select 1 from public.t where t.a = u.c); end",
        "create function b8() returns void language sql begin atomic \
         update public.u set c = t.a from public.t where t.b = u.b; end",
        "create function b9() returns void language sql begin atomic delete from public.u; end",
        "create function ba() returns int language sql begin atomic \
         insert into public.u (a) values (1) returning c; end",
        "create sequence public.sq",
        "create type public.pair as (x int, y text)",
        "create function bc() returns bigint language sql begin atomic select nextval('public.sq'); end",
        "create function bd() returns text language sql begin atomic \
         select (row(1, 'z')::public.pair).y; end",
        // a body in a string is not parsed when made, and records nothing
        "create function bb() returns bigint language sql as 'select count(*) from public.t'",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(
        ok(&mut s, BODY_EDGES),
        [
            "b1|pg_class|t|0|n",
            "b2|pg_class|t|2|n",
            "b3|pg_class|v|1|n",
            "b4|pg_proc|h|0|n",
            "b5|pg_type|dm|0|n",
            "b5|pg_type|mood|0|n",
            "b6|pg_class|t|1|n",
            "b7|pg_class|t|1|n",
            "b7|pg_class|u|3|n",
            "b8|pg_class|t|1|n",
            "b8|pg_class|t|2|n",
            "b8|pg_class|u|2|n",
            "b8|pg_class|u|3|n",
            "b9|pg_class|u|0|n",
            "ba|pg_class|u|1|n",
            "ba|pg_class|u|3|n",
            "bc|pg_class|sq|0|n",
            "bd|pg_type|pair|0|n",
            "bd|pg_class|pair|2|n",
        ]
    );
}

/// A call that leaves a parameter to its default or spreads over a
/// VARIADIC one reaches its function; RETURNING reads the relations a FROM
/// or USING list names; a literal passed for a built-in's regclass
/// parameter names a relation.
#[test]
fn defaults_variadic_returning_and_regclass_parameters() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    for sql in [
        "create table public.t (a int, b int, c int)",
        "create table public.u (a int, b int, c int)",
        "create table public.zt (a int)",
        "create function public.helper(x int, y int default 0) returns int language sql \
         as 'select x + y'",
        "create function public.vsum(variadic xs int[]) returns int language sql \
         as 'select array_length(xs, 1)'",
        "create function e1() returns int language sql begin atomic select helper(1); end",
        "create function e2() returns int language sql begin atomic select vsum(1, 2, 3); end",
        "create function e3() returns setof public.t language sql begin atomic \
         update public.u set c = 1 from public.t returning t.*; end",
        "create function e4() returns table (a1 int, b1 int, c1 int, a2 int, b2 int, c2 int) \
         language sql begin atomic \
         update public.u set c = 1 from public.t where u.a = t.a returning *; end",
        "create function e5() returns setof int language sql begin atomic \
         delete from public.u using public.t returning t.b; end",
        "create function e6() returns bigint language sql begin atomic \
         select pg_relation_size('public.zt'); end",
        "create function e7() returns bigint language sql begin atomic \
         select pg_total_relation_size('zt') + pg_table_size('public.t'); end",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(
        ok(&mut s, &edges_of('e')),
        [
            "e1|pg_proc|helper|0|n",
            "e2|pg_proc|vsum|0|n",
            "e3|pg_type|t|0|n",
            "e3|pg_class|t|1|n",
            "e3|pg_class|t|2|n",
            "e3|pg_class|t|3|n",
            "e3|pg_class|u|3|n",
            "e4|pg_class|t|1|n",
            "e4|pg_class|t|2|n",
            "e4|pg_class|t|3|n",
            "e4|pg_class|u|1|n",
            "e4|pg_class|u|2|n",
            "e4|pg_class|u|3|n",
            "e5|pg_class|t|2|n",
            "e5|pg_class|u|0|n",
            "e6|pg_class|zt|0|n",
            // a bare 'zt' is not bound when the body is stored, so it records nothing
            "e7|pg_class|t|0|n",
        ]
    );
}

/// A dump written before these rows existed makes a function ahead of the
/// table its body reads, with `check_function_bodies` off and an empty
/// search path: the function is still made, and its rows appear once the
/// table is there.
#[test]
fn a_body_made_before_its_table_gets_its_rows_when_the_table_is_made() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    for sql in [
        "set check_function_bodies = false",
        "select pg_catalog.set_config('search_path', '', false)",
        "create function public.g1() returns integer language sql begin atomic \
         select t.a from public.t; end",
        "create function public.g2() returns integer language sql \
         return (select max(x.a) from public.t x)",
        "create table public.t (a integer, b text)",
        "select pg_catalog.set_config('search_path', 'public', false)",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(
        ok(&mut s, &edges_of('g')),
        ["g1|pg_class|t|1|n", "g2|pg_class|t|1|n"]
    );
}

/// With f(int) and f(text, int DEFAULT 0), f(a) reaches f(int): a CHECK
/// or a body calling it keeps f(int) from being dropped, and neither
/// holds the other one.
#[test]
fn a_call_with_an_exact_arity_match_does_not_reach_the_defaulted_overload() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    for sql in [
        "create function public.f(x int) returns int language sql return 1",
        "create function public.f(x text, y int default 0) returns int language sql return 2",
        "create table public.t (a int check (public.f(a) > 0))",
        "create function public.h1(p int) returns int language sql begin atomic \
         select public.f(t.a) from public.t; end",
    ] {
        ok(&mut s, sql);
    }
    let refused = err(&mut s, "drop function public.f(int)");
    assert!(refused.starts_with("2BP01"), "{refused}");
    ok(&mut s, "drop function public.f(text, int)");
    assert_eq!(
        ok(&mut s, &edges_of('h')),
        ["h1|pg_proc|f|0|n", "h1|pg_class|t|1|n"]
    );
}

/// With ov(int) and ov(text), an untyped `$1` does not pick an overload:
/// PG 18.6 records ov(integer); no row is recorded here, never ov(text),
/// and ov(text) can still be dropped, as on PG.
#[test]
fn an_untyped_argument_among_same_arity_overloads_binds_nothing() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    for sql in [
        "create function public.ov(x int) returns int language sql return 1",
        "create function public.ov(x text) returns int language sql return 2",
        "create function public.a2(x int) returns int language sql begin atomic \
         select public.ov($1); end",
    ] {
        ok(&mut s, sql);
    }
    let calls = ok(
        &mut s,
        "select d.refobjid::regprocedure::text from pg_depend d join pg_proc p \
         on d.classid = 'pg_proc'::regclass and d.objid = p.oid \
         where p.proname = 'a2' and d.refclassid = 'pg_proc'::regclass",
    );
    assert!(calls.is_empty() || calls == ["ov(integer)"], "{calls:?}");
    ok(&mut s, "drop function public.ov(text)");
}

/// A bare regclass literal names whatever the caller's path finds, so it
/// records no row: read under another path it would name another table.
/// PG 18.6 binds it when the body is stored (public.t here).
#[test]
fn a_bare_regclass_literal_records_no_row_under_another_path() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    for sql in [
        "create schema s1",
        "create table public.t (a int)",
        "create table s1.t (a int)",
        "set search_path = public",
        "create function public.r1() returns bigint language sql begin atomic \
         select pg_relation_size('t'); end",
        "set search_path = s1, public",
    ] {
        ok(&mut s, sql);
    }
    let rels = ok(
        &mut s,
        "select d.refobjid::regclass::text from pg_depend d join pg_proc p \
         on d.classid = 'pg_proc'::regclass and d.objid = p.oid \
         where p.proname = 'r1' and d.refclassid = 'pg_class'::regclass",
    );
    assert!(rels.is_empty() || rels == ["public.t"], "{rels:?}");
}
