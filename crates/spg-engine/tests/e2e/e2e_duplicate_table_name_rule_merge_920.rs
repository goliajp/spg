//! 9.2.0 — two more places PostgreSQL 18.6 refuses a name given twice
//! (42712). A rule action's top-level FROM shares one level with the
//! rule's `new` and `old`, whatever the event: a SELECT's FROM, an
//! INSERT … SELECT's, an UPDATE's FROM and a DELETE's USING, while a
//! subquery, a set operation's branch, a WITH query and the WHERE are
//! levels of their own. A MERGE whose target and source are reached by
//! one name is refused as the statement is analysed, so a trigger body's
//! EXCEPTION clause catches it where the body's write is put off.

use spg_engine::Engine;

use crate::e2e_duplicate_table_name_920::{answer, run_cases, shown};

const DUP_NEW: &str = "ERROR: 42712: table name \"new\" specified more than once";
const DUP_OLD: &str = "ERROR: 42712: table name \"old\" specified more than once";

/// Each rule and PostgreSQL 18.6's answer.
const RULES: &str = r#"
create table t (a int)
create table u (a int)
create rule r0 as on insert to t do also select 1 from t new	DUP_NEW
create rule r0b as on insert to t do also select 1 from u old	DUP_OLD
create rule r1 as on update to t do also select 1 from t old	DUP_OLD
create rule r1b as on update to t do also select 1 from u new	DUP_NEW
create rule r2 as on delete to t do also select 1 from t new	DUP_NEW
create rule r3 as on delete to t do also select 1 from t old	DUP_OLD
create rule r4 as on insert to t do also select 1 from t as x, t as new	DUP_NEW
create rule r5 as on insert to t do also insert into t select 1 from t new	DUP_NEW
create rule r6 as on insert to t do also select 1 from (select 1 from t new) s
create rule r7 as on insert to t do also select (select 1 from t new)
create rule r8 as on insert to t do also select 1 from u join t new on true	DUP_NEW
create rule r9 as on insert to t do also update u set a = 1 from t new	DUP_NEW
create rule r10 as on insert to t do also delete from u using t old	DUP_OLD
create rule r11 as on insert to t do also update u new set a = 1
create rule r12 as on insert to t do also delete from u old
create rule r13 as on insert to t do also select 1 from t "NEW"
create rule r14 as on insert to t do also select 1 from t "new"	DUP_NEW
create rule r15 as on insert to t do also insert into u values ((select 1 from t new))
create rule r16 as on insert to t do also with c as (select 1 from t new) select 1
create rule r17 as on insert to t do also select 1 from u, lateral (select 1 from t new) s
create rule r18 as on insert to t do also select 1 from t new union select 1
create rule r19 as on insert to t do also select 1 union select 1 from t new
create rule r20 as on insert to t do also (select 1 from t new)	DUP_NEW
create rule r21 as on insert to t do also select 1 from t as new(z)	DUP_NEW
create rule r22 as on insert to t do also select 1 from generate_series(1,2) new	DUP_NEW
create rule r23 as on insert to t do also select 1 from (select 1) new	DUP_NEW
create rule r25 as on insert to t do also insert into u select 1 from t old	DUP_OLD
create rule r27 as on insert to t where exists (select 1 from t new) do also select 1
create rule r28 as on insert to t do also (select 1 from t new; select 2)	DUP_NEW
create rule r29 as on insert to t do also select 1 from t "New"
create rule r30 as on insert to t do also insert into u select 1 from t new union select 2
create rule r31 as on update to t do also update u new set a = 1 from t x
create rule r32 as on update to t do also delete from u using t new	DUP_NEW
"#;

fn rule_answer(e: &mut Engine, sql: &str) -> String {
    let got = answer(e, sql);
    got.replace(DUP_NEW, "DUP_NEW").replace(DUP_OLD, "DUP_OLD")
}

#[test]
fn a_rule_action_binding_new_or_old_again_is_refused() {
    run_cases(RULES, rule_answer);
}

/// The answer with its DETAIL, which PostgreSQL gives the MERGE refusal.
fn detailed(e: &mut Engine, sql: &str) -> String {
    match e.execute(sql) {
        Ok(r) => shown(Ok(r)),
        Err(err) => {
            let (code, msg) = spg_engine::sqlstate::error_to_wire(&err);
            // without the CONTEXT line a trigger's error carries
            let msg = msg.split("\nCONTEXT:").next().unwrap_or_default();
            let (primary, detail, _) = spg_engine::sqlstate::split_detail_and_hint(msg);
            let primary = primary.trim_start_matches("parse: ");
            match detail {
                Some(d) => format!("ERROR: {code}: {primary} DETAIL: {d}"),
                None => format!("ERROR: {code}: {primary}"),
            }
        }
    }
}

const CLASH: &str = "ERROR: 42712: name \"log\" specified more than once DETAIL: The name is used both as MERGE target table and data source.";

/// Each MERGE and PostgreSQL 18.6's answer, except a join as the source:
/// SPG does not parse one yet, where PostgreSQL runs `t join u` and
/// refuses `t join t` with 42712.
const MERGES: &str = r#"
create table t (v int)
create table u (v int)
create table log (x int)
create schema s2
create table s2.log (x int)
merge into log using log on true when matched then do nothing	CLASH
merge into log using public.log on true when matched then do nothing	CLASH
merge into log using s2.log on true when matched then do nothing	CLASH
merge into log l using t l on true when matched then do nothing	ERROR: 42712: name "l" specified more than once DETAIL: The name is used both as MERGE target table and data source.
merge into log using (select 1) log on true when matched then do nothing	CLASH
merge into log using (select 1 from t, t) log on true when matched then do nothing	DUP_T
merge into log using log on exists (select 1 from u, u) when matched then do nothing	CLASH
merge into log l using log on true when matched then do nothing
merge into log using log l on true when matched then do nothing
with log as (select 1 x) merge into log using log on true when matched then do nothing	CLASH
merge into log using generate_series(1,2) log on true when matched then do nothing	CLASH
merge into log using nosuch log on true when matched then do nothing	ERROR: 42P01: relation "nosuch" does not exist
merge into nosuch using log nosuch on true when matched then do nothing	ERROR: 42P01: relation "nosuch" does not exist
explain merge into log using log on true when matched then do nothing	CLASH
prepare pm as merge into log using log on true when matched then do nothing	CLASH
prepare pm as merge into log l using log on true when matched then do nothing
execute pm
merge into log using t join u on true on true when matched then do nothing	ERROR: 42601: syntax error at or near "join"
merge into log using t join t on true on true when matched then do nothing	ERROR: 42601: syntax error at or near "join"
delete from public.u using t, t	DUP_T
update public.u set v = 1 from t, t	DUP_T
merge into public.u using t u on true when matched then do nothing	ERROR: 42712: name "u" specified more than once DETAIL: The name is used both as MERGE target table and data source.
delete from public.nosuch using t, t	ERROR: 42P01: relation "public.nosuch" does not exist
merge into public.nosuch using t nosuch on true when matched then do nothing	ERROR: 42P01: relation "public.nosuch" does not exist
create temp table tmpo (x int)
delete from public.tmpo using t, t	ERROR: 42P01: relation "public.tmpo" does not exist
delete from tmpo using t, t	DUP_T
insert into public.tmpo select 1 from t, t	ERROR: 42P01: relation "public.tmpo" does not exist
update public.tmpo set x = 1 from t, t	ERROR: 42P01: relation "public.tmpo" does not exist
insert into public.u select 1 from t, t	DUP_T
create sequence sq
delete from public.sq using t, t	DUP_T
create materialized view mv as select 1 a
delete from public.mv using t, t	DUP_T
create view vv as select 1 a
delete from public.vv using t, t	DUP_T
create table unnamed_subquery (x int)
merge into unnamed_subquery using (select 1) on true when matched then do nothing	ERROR: 42712: name "unnamed_subquery" specified more than once DETAIL: The name is used both as MERGE target table and data source.
merge into unnamed_subquery using (select 1) x on true when matched then do nothing
merge into t using (select 1) on true when matched then do nothing
create table public.pg_class (x int)
merge into pg_class using pg_class on true when matched then do nothing	ERROR: 42712: name "pg_class" specified more than once DETAIL: The name is used both as MERGE target table and data source.
merge into public.pg_class using pg_class on true when matched then do nothing	ERROR: 42712: name "pg_class" specified more than once DETAIL: The name is used both as MERGE target table and data source.
merge into pg_class using public.pg_class on true when matched then do nothing	ERROR: 42712: name "pg_class" specified more than once DETAIL: The name is used both as MERGE target table and data source.
"#;

fn merge_answer(e: &mut Engine, sql: &str) -> String {
    detailed(e, sql).replace(CLASH, "CLASH")
}

#[test]
fn a_merge_naming_its_target_again_is_refused_as_analysed() {
    run_cases(MERGES, merge_answer);
}

/// A trigger body's MERGE, put off under a cascade, is refused where the
/// body reaches it: its EXCEPTION clause catches the refusal.
const CAUGHT: &str = r#"
create table t (v int)
insert into t values (1), (2)
create table log (x int)
create table parent (id int primary key)
create table c (id int, pid int references parent on delete cascade)
create function trg() returns trigger language plpgsql as $$ begin begin merge into log using log on true when matched then do nothing; exception when duplicate_alias then insert into log values (-1); end; return old; end $$
create trigger tg before delete on c for each row execute function trg()
insert into parent values (1)
insert into c values (10, 1)
delete from parent where id = 1
select (select count(*) from parent), (select count(*) from c), (select string_agg(x::text, ',' order by x) from log)	0|0|-1
create table c2 (id int, pid int references parent on delete cascade)
create function trg2() returns trigger language plpgsql as $$ begin merge into log using log on true when matched then do nothing; return old; end $$
create trigger tg2 before delete on c2 for each row execute function trg2()
insert into parent values (2)
insert into c2 values (20, 2)
delete from parent where id = 2	CLASH
select (select count(*) from parent), (select count(*) from c2)	1|1
do $$ begin merge into log using log on true when matched then do nothing; exception when duplicate_alias then insert into log values (-3); end $$
select string_agg(x::text, ',' order by x) from log	-3,-1
"#;

#[test]
fn a_put_off_merge_naming_its_target_again_is_caught_by_the_body() {
    run_cases(CAUGHT, merge_answer);
}
