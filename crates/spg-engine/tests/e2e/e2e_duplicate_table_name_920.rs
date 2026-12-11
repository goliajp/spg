//! 9.2.0 — two FROM items of one level reached by one name, which
//! PostgreSQL 18.6 refuses as `table name "t" specified more than once`
//! (42712): an alias, a WITH query, a subquery, a function or an UPDATE's
//! or DELETE's target beside an item of its name, and two unaliased
//! relations of one bare name that are the same relation. Two that are
//! different relations (`FROM t, s2.t` with `t` reaching `public.t`) are
//! read apart. SPG read every such statement, and refused `PREPARE p AS
//! SELECT * FROM t, public.t WHERE public.t.v = 1` under `s2, public`,
//! which PostgreSQL prepares, as an ambiguous column.

use spg_engine::{Engine, QueryResult};

pub(crate) const DUP_T: &str = "ERROR: 42712: table name \"t\" specified more than once";
pub(crate) const DUP_U: &str = "ERROR: 42712: table name \"u\" specified more than once";

/// Each statement and PostgreSQL 18.6's answer: its rows, columns joined
/// by `|` and rows by `\n`, or its error's SQLSTATE and message; none
/// for a statement that answers nothing.
const CASES: &str = r#"
create schema s2
create table t (v int)
create table s2.t (v int)
create table u (v int)
insert into t values (1)
insert into s2.t values (2)
insert into u values (3)
create view vv as select 5 as v
create view s2.vv as select 6 as v
set search_path = public, s2
select * from t, public.t	DUP_T
select * from t, s2.t	1|2
select * from t join public.t on true	DUP_T
select * from t join s2.t on true	1|2
select * from t, t	DUP_T
select * from t a, t a	ERROR: 42712: table name "a" specified more than once
select * from t a, t	1|1
select * from t a, u A	ERROR: 42712: table name "a" specified more than once
with t as (select 9 v) select * from t, public.t	DUP_T
with t as (select 9 v) select * from t, t	DUP_T
select * from (select 1) t, t	DUP_T
select * from t, lateral (select 1) t	DUP_T
select * from generate_series(1,2) t, s2.t	DUP_T
select * from generate_series(1,2), generate_series(1,3)	ERROR: 42712: table name "generate_series" specified more than once
select * from t join u using (v), u	ERROR: 42712: table name "u" specified more than once
select * from (t join u on true) j, t	1|3|1
select * from t left join (u join t on true) on true	DUP_T
select (select count(*) from t, t)	DUP_T
select * from t where exists (select 1 from u, u)	ERROR: 42712: table name "u" specified more than once
select 1 from t, t where false	DUP_T
explain select * from t, t	DUP_T
select * from vv, s2.vv	5|6
select * from vv, vv	ERROR: 42712: table name "vv" specified more than once
update t set v = v from t	DUP_T
delete from t using t	DUP_T
delete from t using public.t	DUP_T
delete from t using s2.t where false
insert into u select 1 from t, t	DUP_T
set search_path = s2, public
select * from t, public.t	2|1
select * from t, s2.t	DUP_T
update t set v = v from s2.t	DUP_T
delete from public.t using t where false
create temp table t (v int)
insert into pg_temp.t values (7)
select * from t, pg_temp.t	DUP_T
select * from t, t	DUP_T
"#;

/// Statements that carry a query, and catalog relations the parser renames:
/// an unaliased one is a relation of its own, reached by the name it was
/// written by.
const STATEMENTS: &str = r#"
create table t (v int)
create table u (v int)
create table columns (a int)
create view vd as select 1 as x from t, t	DUP_T
select count(*) from pg_class where relname = 'vd'	0
create table cta as select 1 as x from t, t	DUP_T
select 1 as x into cta2 from t, t	DUP_T
create materialized view mv as select 1 as x from t, t	DUP_T
copy (select 1 from t, t) to stdout	DUP_T
create rule r as on insert to u do also delete from t using u, u	DUP_U
create rule r2 as on insert to u where exists (select 1 from t, t) do also nothing	DUP_T
create policy pol on t using (exists (select 1 from u, u))	DUP_U
values ((select 1 from t, t))	DUP_T
explain update t set v = 1 from t	DUP_T
declare c cursor with hold for select 1 from t, t	DUP_T
merge into t using (select 1 as v from u, u) s on true when matched then do nothing	DUP_U
prepare pp as select 1 from u, u	DUP_U
prepare pd(int) as delete from t where v = -$1 and exists (select 1 from u, u)	DUP_U
select count(*) from information_schema.columns, columns where false	0
select count(*) from information_schema.columns columns, columns where false	ERROR: 42712: table name "columns" specified more than once
select count(*) from information_schema.columns as columns, public.columns where false	ERROR: 42712: table name "columns" specified more than once
select count(*) from pg_class, pg_class where false	ERROR: 42712: table name "pg_class" specified more than once
select count(*) from pg_class, pg_catalog.pg_class where false	ERROR: 42712: table name "pg_class" specified more than once
select count(*) from pg_catalog.pg_class pg_class, pg_class where false	ERROR: 42712: table name "pg_class" specified more than once
select count(*) from information_schema.columns, information_schema.columns where false	ERROR: 42712: table name "columns" specified more than once
select count(*) from information_schema.tables, pg_catalog.pg_tables where false	0
select count(*) from pg_class class, pg_class where false	0
create table public.pg_type (x int)
select count(*) from pg_type, public.pg_type where false	0
select count(*) from pg_catalog.pg_type, pg_type where false	ERROR: 42712: table name "pg_type" specified more than once
select 1 from (t join u using (v)), u	DUP_U
"#;

pub(crate) fn answer(e: &mut Engine, sql: &str) -> String {
    shown(e.execute(sql))
}

/// A statement through the plan cache, as a host's Parse sends it.
pub(crate) fn answer_prepared(e: &mut Engine, sql: &str) -> String {
    match e.prepare_cached(sql) {
        Ok(stmt) => shown(e.execute_prepared(stmt, &[])),
        Err(p) => shown(Err(spg_engine::EngineError::Parse(p))),
    }
}

pub(crate) fn shown(result: Result<QueryResult, spg_engine::EngineError>) -> String {
    match result {
        Ok(QueryResult::Rows { rows, .. }) => (rows.iter())
            .map(|r| {
                (r.values.iter())
                    .map(spg_engine::eval::value_to_text)
                    .collect::<Vec<_>>()
                    .join("|")
            })
            .collect::<Vec<_>>()
            .join("\\n"),
        Ok(_) => String::new(),
        Err(err) => {
            let (code, msg) = spg_engine::sqlstate::error_to_wire(&err);
            let (primary, _, _) = spg_engine::sqlstate::split_detail_and_hint(&msg);
            // the engine's class prefix, which the wire drops
            let primary = primary
                .trim_start_matches("eval: ")
                .trim_start_matches("parse: ");
            format!("ERROR: {code}: {primary}")
        }
    }
}

pub(crate) fn run_cases(cases: &str, answer: fn(&mut Engine, &str) -> String) {
    let mut e = Engine::new();
    let mut wrong = Vec::new();
    for line in cases.lines().filter(|l| !l.is_empty()) {
        let (sql, want) = line.split_once('\t').unwrap_or((line, ""));
        let want = want.replace("DUP_T", DUP_T).replace("DUP_U", DUP_U);
        let got = answer(&mut e, sql);
        if got != want {
            wrong.push(format!("{sql}\n  want {want}\n  got  {got}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn a_name_given_twice_at_one_level_is_refused() {
    run_cases(CASES, answer);
}

#[test]
fn a_name_given_twice_is_refused_at_parse() {
    run_cases(CASES, answer_prepared);
}

#[test]
fn a_statement_carrying_a_query_is_refused_too() {
    run_cases(STATEMENTS, answer);
}

#[test]
fn a_statement_carrying_a_query_is_refused_at_parse() {
    run_cases(STATEMENTS, answer_prepared);
}

/// Whether `t` and `s2.t` are one relation is the search path's answer,
/// so the plan cache keeps no answer across a change of path.
#[test]
fn a_cached_statement_is_refused_when_the_path_makes_its_names_one() {
    let mut e = Engine::new();
    for sql in CASES.lines().skip(1).take(7) {
        let (sql, _) = sql.split_once('\t').unwrap_or((sql, ""));
        assert_eq!(answer(&mut e, sql), "", "{sql}");
    }
    for (path, select, delete) in [
        ("public, s2", "1|2", ""),
        ("s2, public", DUP_T, DUP_T),
        ("public, s2", "1|2", ""),
    ] {
        assert_eq!(answer(&mut e, &format!("set search_path = {path}")), "");
        assert_eq!(
            answer_prepared(&mut e, "select * from t, s2.t"),
            select,
            "{path}"
        );
        let sql = "delete from t using s2.t where false";
        assert_eq!(answer_prepared(&mut e, sql), delete, "{path}");
    }
}

/// PREPARE analyses its statement with its names bound as when it is
/// sent alone: PostgreSQL 18.6 prepares `p2` and answers `2|1`.
#[test]
fn prepare_binds_names_as_a_statement_sent_alone() {
    let mut e = Engine::new();
    for sql in CASES.lines().skip(1).take(7) {
        let (sql, _) = sql.split_once('\t').unwrap_or((sql, ""));
        assert_eq!(answer(&mut e, sql), "", "{sql}");
    }
    assert_eq!(answer(&mut e, "set search_path = s2, public"), "");
    let p2 = "prepare p2 as select * from t, public.t where public.t.v = 1";
    assert_eq!(answer(&mut e, p2), "");
    assert_eq!(answer(&mut e, "execute p2"), "2|1");
    assert_eq!(answer(&mut e, "prepare p3 as select * from t, t"), DUP_T);
}
