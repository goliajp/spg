//! 9.2.0 — a FROM name given twice in a routine's body. PostgreSQL 18.6
//! refuses an SQL function's or procedure's body when it is created, or,
//! created with `check_function_bodies = off`, when it is called; a
//! PL/pgSQL body and a DO block when the statement runs; and a body whose
//! two names the search path makes one when it is called under that path.

use spg_engine::Engine;

use crate::e2e_duplicate_table_name_920::{answer, run_cases};

/// The answer without the CONTEXT line a call's error carries.
fn primary(e: &mut Engine, sql: &str) -> String {
    let got = answer(e, sql);
    String::from(got.split("\nCONTEXT:").next().unwrap_or_default())
}

const ROUTINES: &str = r#"
create schema s2
create table t (v int)
create table s2.t (v int)
create table u (v int)
create function f1() returns int language sql as 'select (select 1 from t, t)'	DUP_T
create function f2() returns setof int language sql as 'select 1 from t, t'	DUP_T
create function f5() returns int language sql as 'select 1 from t, t'	DUP_T
create procedure p1() language sql as 'delete from t using u, u'	DUP_U
create function f6() returns int language sql begin atomic select 1 from t, t; end	DUP_T
set check_function_bodies = off
create function f3() returns setof int language sql as 'select 1 from t, t'
create function f4() returns int language sql as 'select 1 from t, t'
create procedure p2() language sql as 'delete from t using u, u'
create function f7() returns int language sql as 'select (select 1 from t, t)'
create function f8() returns int language sql as 'select 1 from t, t; select 2'
reset check_function_bodies
select f7()	DUP_T
select f8()	DUP_T
select * from f3()	DUP_T
select f4()	DUP_T
call p2()	DUP_U
create function g1() returns setof int language plpgsql as $$ begin return query select 1 from t, t; end $$
select * from g1()	DUP_T
create function g2() returns int language plpgsql as $$ begin return (select 1 from t, t limit 1); end $$
select g2()	DUP_T
create procedure g3() language plpgsql as $$ begin delete from t using u, u; end $$
call g3()	DUP_U
do $$ begin delete from t using u, u; end $$	DUP_U
do $$ begin perform 1 from t, t; end $$	DUP_T
create function h1() returns bigint language sql as 'select count(*) from t, s2.t'
select h1()	0
set search_path = s2, public
select public.h1()	DUP_T
"#;

#[test]
fn a_routine_body_naming_one_item_twice_is_refused() {
    run_cases(ROUTINES, primary);
}

/// Earlier builds stored a body naming a catalog relation as
/// `__spg_info_columns AS columns`; read back, that alias is the name the
/// relation was written by, not one the body wrote, so the body still
/// answers with a user table of that name beside it.
const STORED_CATALOG_NAMES: &str = r#"
create table columns (a int)
create table pg_class (a int)
create function k1() returns bigint language sql begin atomic select count(*) from __spg_info_columns as columns, columns; end
select k1()	0
create function k2() returns bigint language sql begin atomic select count(*) from __spg_pg_class as pg_class, public.pg_class; end
select k2()	0
set check_function_bodies = off
create function k3() returns bigint language sql as 'select count(*) from __spg_info_columns as columns, columns'
reset check_function_bodies
select k3()	0
select count(*) from information_schema.columns columns, columns	DUP_COLUMNS
"#;

#[test]
fn a_catalog_name_stored_in_its_old_printed_form_is_not_an_alias() {
    let dup = "ERROR: 42712: table name \"columns\" specified more than once";
    run_cases(&STORED_CATALOG_NAMES.replace("DUP_COLUMNS", dup), primary);
}
