//! 9.2.0 — a FROM name given twice that the search path does not reach is
//! a relation that does not exist (42P01), not a name given twice
//! (42712): PostgreSQL 18.6 looks the first item up before it compares
//! the second's name with it. With the path reaching the relation the
//! answer stays 42712; a temporary table, a `pg_catalog` relation and a
//! name written with its schema are reached whatever the path. Expected
//! answers are PostgreSQL 18.6's.

use spg_engine::Engine;

use crate::e2e_duplicate_table_name_920::{answer, answer_prepared, run_cases};

const MISSING: &str = "ERROR: 42P01: relation \"t2\" does not exist";
const DUP: &str = "ERROR: 42712: table name \"t2\" specified more than once";

/// The answer without the QUERY and CONTEXT lines a body's error carries.
fn primary(e: &mut Engine, sql: &str) -> String {
    let got = answer(e, sql);
    String::from(got.split('\n').next().unwrap_or_default())
}

fn cases(text: &str) -> String {
    text.replace("MISSING", MISSING).replace("DUP", DUP)
}

const PLAIN: &str = r#"
create table t2 (a int)
create schema nowhere
set search_path = nowhere
select count(*) from public.t2	0
select count(*) from t2	MISSING
select 1 from t2, t2	MISSING
select 1 from t2 x, t2	MISSING
select 1 from public.t2, t2	MISSING
select 1 from t2, public.t2	MISSING
select 1 from t2 join t2 on true	MISSING
select (select 1 from t2, t2)	MISSING
select 1 from nosuch, t2, t2	ERROR: 42P01: relation "nosuch" does not exist
select 1 from public.t2, public.t2	DUP
select 1 from nowhere.t2, nowhere.t2	ERROR: 42P01: relation "nowhere.t2" does not exist
select 1 from pg_class, pg_class	ERROR: 42712: table name "pg_class" specified more than once
select 1 from pg_catalog.pg_class, pg_class	ERROR: 42712: table name "pg_class" specified more than once
delete from public.t2 using t2, t2	MISSING
update public.t2 set a = 1 from t2, t2	MISSING
insert into public.t2 select 1 from t2, t2	MISSING
prepare p1 as select 1 from t2, t2	MISSING
create temp table t3 (a int)
select 1 from t3, t3	ERROR: 42712: table name "t3" specified more than once
create temp table t2 (a int)
select 1 from t2, t2	DUP
select 1 from t2, public.t2
drop table pg_temp.t2
select 1 from t2, t2	MISSING
reset search_path
select 1 from t2, t2	DUP
select 1 from public.t2, t2	DUP
prepare p2 as select 1 from t2, t2	DUP
"#;

#[test]
fn a_name_the_path_does_not_reach_is_missing() {
    run_cases(&cases(PLAIN), primary);
}

#[test]
fn a_name_the_path_does_not_reach_is_missing_at_parse() {
    run_cases(&cases(PLAIN), answer_prepared);
}

const BODIES: &str = r#"
create table t2 (a int)
create table log (w text)
create schema nowhere
set search_path = nowhere
do $$ begin perform 1 from t2, t2; end $$	MISSING
do $$ declare v int; begin select 1 into v from t2, t2; end $$	MISSING
do $$ begin perform 1 from t2, t2; exception when undefined_table then insert into public.log values ('u1'); when duplicate_alias then insert into public.log values ('d1'); end $$
do $$ declare v int; begin select 1 into v from t2, t2; exception when undefined_table then insert into public.log values ('u2'); when duplicate_alias then insert into public.log values ('d2'); end $$
create function f1() returns int language plpgsql as $$ begin perform 1 from t2, t2; return 1; end $$
select f1()	MISSING
create function f2() returns int language plpgsql as $$ declare v int; begin select 1 into v from t2, t2; return v; end $$
select f2()	MISSING
create function f3() returns int language plpgsql as $$ begin perform 1 from t2, t2; return 1; exception when undefined_table then return 0; when duplicate_alias then return 2; end $$
select f3()	0
create view v1 as select 1 from t2, t2	MISSING
create function s1() returns int language sql as $$ select 1 from t2, t2 $$	MISSING
set check_function_bodies = off
create function s2() returns int language sql as $$ select 1 from t2, t2 $$
select s2()	MISSING
reset check_function_bodies
reset search_path
do $$ begin perform 1 from t2, t2; end $$	DUP
do $$ begin perform 1 from t2, t2; exception when undefined_table then insert into public.log values ('u3'); when duplicate_alias then insert into public.log values ('d3'); end $$
select nowhere.f1()	DUP
select nowhere.f3()	2
select nowhere.s2()	DUP
create view v2 as select 1 from t2, t2	DUP
create function s3() returns int language sql as $$ select 1 from t2, t2 $$	DUP
select string_agg(w, ',' order by w) from log	d3,u1,u2
"#;

#[test]
fn a_body_reads_the_name_as_missing_too() {
    run_cases(&cases(BODIES), primary);
}

/// What the path reaches first may be a sequence, a materialized view or
/// a view in front of a table of the same name elsewhere: the name is
/// found, and two of it are a name given twice. (A sequence joined with
/// another relation is not read yet, so only its duplicate is pinned.)
const IN_FRONT: &str = r#"
create schema sa
create table public.s (a int)
create sequence sa.s
create table sa.t (a int)
create table public.t (a int)
create table public.m (a int)
create materialized view sa.m as select 1 as a
create table public.v (a int)
create view sa.v as select 1 as a
set search_path = sa
select 1 from s, s	ERROR: 42712: table name "s" specified more than once
select 1 from m, sa.t, public.t
select 1 from m, m	ERROR: 42712: table name "m" specified more than once
select 1 from m, public.m
select 1 from v, sa.t, public.t
select 1 from v, v	ERROR: 42712: table name "v" specified more than once
create view vv as select 1 from s, s	ERROR: 42712: table name "s" specified more than once
"#;

#[test]
fn a_sequence_or_view_the_path_reaches_first_is_found() {
    run_cases(IN_FRONT, primary);
}

#[test]
fn a_sequence_or_view_the_path_reaches_first_is_found_at_parse() {
    run_cases(IN_FRONT, answer_prepared);
}

/// The refusal points at the first FROM item the path does not reach, as
/// PostgreSQL's cursor does (`select 1 from public.t2, t2` at the second).
#[test]
fn the_refusal_points_at_the_missing_item() {
    let mut e = Engine::new();
    for sql in [
        "create table t2 (a int)",
        "create schema nowhere",
        "set search_path = nowhere",
    ] {
        e.execute(sql).unwrap();
    }
    for (sql, at) in [
        ("select 1 from t2, t2", "t2, t2"),
        ("select 1 from public.t2, t2", "t2"),
        ("select 1 from t2, public.t2", "t2, public.t2"),
    ] {
        let Err(err) = e.prepare_cached(sql) else {
            panic!("{sql} was prepared");
        };
        let (_, offsets) =
            spg_sql::lexer::tokenize_with_offsets(sql, spg_sql::lexer::Dialect::PG).unwrap();
        let pos = *offsets.get(err.token_pos).expect(sql);
        assert_eq!(&sql[pos..], at, "{sql}");
    }
}
