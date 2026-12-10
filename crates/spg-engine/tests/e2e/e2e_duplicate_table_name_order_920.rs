//! 9.2.0 — a FROM name given twice, met after a relation that does not
//! exist: PostgreSQL 18.6 analyses a statement's parts in order and
//! refuses the missing relation first (42P01), a DML target before the
//! rest. A statement read where two names are apart only by the search
//! path is checked again when it runs under another path: EXECUTE, and
//! the read-only entry a host's autocommit SELECT takes.

use spg_engine::Engine;

use crate::e2e_duplicate_table_name_920::{DUP_T, answer, answer_prepared, run_cases};

/// Each statement and PostgreSQL 18.6's answer, as in
/// `e2e_duplicate_table_name_920`.
const ORDERED: &str = r#"
create table t (v int)
create table u (v int)
select 1 from nosuch, t, t	ERROR: 42P01: relation "nosuch" does not exist
select 1 from t, t, nosuch	DUP_T
select 1 from t, nosuch, t	ERROR: 42P01: relation "nosuch" does not exist
select 1 from t, t x, nosuch, t x	ERROR: 42P01: relation "nosuch" does not exist
select 1 from t, nosuch as t	ERROR: 42P01: relation "nosuch" does not exist
select nosuchcol from t, t	DUP_T
select 1 from t, t where exists (select 1 from nosuch)	DUP_T
select 1 from nosuch union select 1 from t, t	ERROR: 42P01: relation "nosuch" does not exist
select 1 from t, t union select 1 from nosuch	DUP_T
with c as (select 1 from nosuch) select 1 from t, t	ERROR: 42P01: relation "nosuch" does not exist
with c as (select 1 from t, t) select 1 from nosuch	DUP_T
select 1 from s9.t, t, t	ERROR: 42P01: relation "s9.t" does not exist
select 1 from t join u on exists (select 1 from nosuch), t	ERROR: 42P01: relation "nosuch" does not exist
select 1 from t join t on exists (select 1 from nosuch)	DUP_T
select 1 from t group by (select 1 from nosuch) order by (select 1 from u, u)	DUP_U
select 1 from t where exists (select 1 from nosuch) order by (select 1 from u, u)	ERROR: 42P01: relation "nosuch" does not exist
select (select 1 from nosuch) from t where exists (select 1 from u, u)	ERROR: 42P01: relation "nosuch" does not exist
select 1 from t limit (select 1 from nosuch) offset (select 1 from u, u)	DUP_U
select 1 from t group by (select 1 from u, u) having exists (select 1 from nosuch)	ERROR: 42P01: relation "nosuch" does not exist
select 1 from t, lateral (select 1 from nosuch) a, t	ERROR: 42P01: relation "nosuch" does not exist
update nosuch set v = 1 from u, u	ERROR: 42P01: relation "nosuch" does not exist
update t set v = 1 from nosuch, t	ERROR: 42P01: relation "nosuch" does not exist
update t set v = (select 1 from u, u) where exists (select 1 from nosuch)	ERROR: 42P01: relation "nosuch" does not exist
update t set v = (select 1 from nosuch) where exists (select 1 from u, u)	DUP_U
delete from t using u, nosuch, u	ERROR: 42P01: relation "nosuch" does not exist
delete from nosuch using t, t	ERROR: 42P01: relation "nosuch" does not exist
delete from t where exists (select 1 from nosuch) returning (select 1 from u, u)	ERROR: 42P01: relation "nosuch" does not exist
insert into nosuch select 1 from t, t	ERROR: 42P01: relation "nosuch" does not exist
insert into t values ((select 1 from nosuch)), ((select 1 from u, u))	ERROR: 42P01: relation "nosuch" does not exist
insert into t select 1 from t, t returning (select 1 from nosuch)	DUP_T
merge into nosuch using (select 1 as v from t, t) s on true when matched then do nothing	ERROR: 42P01: relation "nosuch" does not exist
merge into t using nosuch on true when matched then update set v = (select 1 from u, u)	ERROR: 42P01: relation "nosuch" does not exist
copy (select 1 from nosuch, t, t) to stdout	ERROR: 42P01: relation "nosuch" does not exist
create view vd2 as select 1 from nosuch, t, t	ERROR: 42P01: relation "nosuch" does not exist
"#;

#[test]
fn a_missing_relation_met_first_is_refused_first() {
    run_cases(ORDERED, answer);
}

#[test]
fn a_missing_relation_met_first_is_refused_first_at_parse() {
    run_cases(ORDERED, answer_prepared);
}

/// Where PostgreSQL 18.6 raises another error before the second name
/// (a column, an input, a function), SPG still refuses the statement.
#[test]
fn an_earlier_error_of_another_kind_still_refuses() {
    let mut e = Engine::new();
    for sql in ["create table t (v int)", "create table u (v int)"] {
        assert_eq!(answer(&mut e, sql), "");
    }
    for sql in [
        "with c as (select nosuchcol from t) select * from t, t",
        "select 1 from (select nosuchcol from t) s, t, t",
        "select 1 from t join u on nosuch = 1, t",
        "select 1 from generate_series(1, 'x') g, t, t",
        "select 1 from nosuch_fn() f, t, t",
    ] {
        assert!(answer(&mut e, sql).starts_with("ERROR: "), "{sql}");
    }
}

fn setup(e: &mut Engine) {
    for sql in [
        "create schema s2",
        "create table t (v int)",
        "create table s2.t (v int)",
        "create table u (v int)",
        "set search_path = public, s2",
    ] {
        assert_eq!(answer(e, sql), "", "{sql}");
    }
}

/// PREPARE under one path, EXECUTE under one where `t` is `s2.t`.
#[test]
fn execute_is_refused_when_the_path_makes_its_names_one() {
    let mut e = Engine::new();
    setup(&mut e);
    let prepared = [
        "prepare q as select count(*) from t, s2.t",
        "prepare d as delete from t using s2.t where false",
        "prepare n as select count(*) from s2.t left join (t join u on true) on true",
    ];
    for sql in prepared {
        assert_eq!(answer(&mut e, sql), "", "{sql}");
    }
    assert_eq!(answer(&mut e, "execute q"), "0");
    assert_eq!(answer(&mut e, "execute d"), "");
    assert_eq!(answer(&mut e, "execute n"), "0");
    assert_eq!(answer(&mut e, "set search_path = s2, public"), "");
    for sql in ["execute q", "execute d", "execute n"] {
        assert_eq!(answer(&mut e, sql), DUP_T, "{sql}");
    }
}

/// A parenthesised join's relation and one of its bare name around it:
/// the plan cache keeps no answer across a change of path.
#[test]
fn a_cached_nested_join_is_refused_when_the_path_makes_its_names_one() {
    let mut e = Engine::new();
    setup(&mut e);
    let sql = "select count(*) from s2.t left join (t join u on true) on true";
    for (path, want) in [
        ("public, s2", "0"),
        ("s2, public", DUP_T),
        ("public, s2", "0"),
    ] {
        assert_eq!(answer(&mut e, &format!("set search_path = {path}")), "");
        assert_eq!(answer_prepared(&mut e, sql), want, "{path}");
    }
}

/// The read-only entry an autocommit SELECT over the wire takes.
#[test]
fn the_read_only_entry_refuses_too() {
    let mut e = Engine::new();
    setup(&mut e);
    let refused = Some(String::from(
        "parse: table name \"t\" specified more than once",
    ));
    let read = e.execute_readonly("select * from t, t").err();
    assert_eq!(read.map(|e| e.to_string()), refused);
    let streamed = e.prepare_select_streaming("select * from t, t").err();
    assert_eq!(streamed.map(|e| e.to_string()), refused);
    let apart = e.prepare_select_streaming("select * from t, s2.t").unwrap();
    assert!(apart.depends_on_functions);
    let alone = e.prepare_select_streaming("select * from t, u").unwrap();
    assert!(!alone.depends_on_functions);
}
