//! 9.2.0 — two relations of one FROM list that share a bare name
//! (`s2.t` and `public.t`), as PostgreSQL 18.6 reads them: a qualifier
//! written with a schema reads its own relation, a bare `t.v` is
//! ambiguous (42P09), and a schema no item has is an invalid reference
//! (42P01). Also through the search path (`FROM t, public.t` with `s2`
//! first) and in SQL-standard and string-bodied functions and procedures.
//! SPG refused every schema-written reference as ambiguous, refused
//! `s2.t.v` over a path-reached `t` as invalid, and refused a function
//! reading `s2.u.v` over a path-reached `u` at CREATE.

use spg_engine::{Engine, QueryResult};

/// Each statement and PostgreSQL 18.6's answer: its rows, columns joined
/// by `|` and rows by `\n`, or its error's SQLSTATE and message.
const CASES: &str = r#"
create schema s2	
create table t (v int, w text)	
create table s2.t (v int)	
create table s2.u (v int)	
create table log1 (x bigint)	
insert into t values (1, 'a'), (2, 'b')	
insert into s2.t values (2), (10)	
insert into s2.u values (20), (2)	
select count(*) from s2.t, public.t where s2.t.v = public.t.v	1
select public.t.w, s2.t.v from s2.t, public.t where s2.t.v = public.t.v	b|2
select count(*) from s2.t, t where s2.t.v = public.t.v	1
select count(*) from t, s2.t where public.t.w = 'b' and s2.t.v = 2	1
select public.t.v from s2.t, public.t order by 1	1\n1\n2\n2
select s2.t.* from s2.t, public.t where s2.t.v = public.t.v	2
select public.t.* from s2.t, public.t where s2.t.v = public.t.v	2|b
select count(*) from s2.t join public.t on s2.t.v = public.t.v	1
select count(*) from s2.t, public.t where exists (select 1 from s2.u where u.v = s2.t.v and u.v = public.t.v)	1
select (select count(*) from s2.t, public.t where s2.t.v = public.t.v)	1
select count(*) from s2.t, public.t where t.v = 2	ERROR: 42P09: table reference "t" is ambiguous
select count(*) from s2.t, t where s2.t.v = t.v	ERROR: 42P09: table reference "t" is ambiguous
select count(*) from s2.t, public.t where public.t.nosuch = 1	ERROR: 42703: column t.nosuch does not exist
select count(*) from s2.t, public.t where s3.t.v = 1	ERROR: 42P01: invalid reference to FROM-clause entry for table "t"\nDETAIL: There is an entry for table "t", but it cannot be referenced from this part of the query.
create function f1() returns bigint language sql begin atomic select count(*) from s2.t, public.t where s2.t.v = public.t.v; end	
create function f2() returns bigint language sql return (select count(*) from s2.t, public.t where s2.t.v = public.t.v)	
create function f3() returns bigint language sql as 'select count(*) from s2.t, public.t where s2.t.v = public.t.v'	
create function f4() returns text language sql begin atomic select public.t.w from s2.t, public.t where s2.t.v = public.t.v; end	
create function f5() returns bigint language sql begin atomic select count(*) from s2.t, public.t where t.v = 2; end	ERROR: 42P09: table reference "t" is ambiguous
create procedure p1() language sql begin atomic insert into log1 select count(*) from s2.t, public.t where s2.t.v = public.t.v; end	
create procedure p2() language sql as 'insert into log1 select count(*) from s2.t, public.t where s2.t.v = public.t.v'	
set search_path = s2, public	
select count(*) from t, public.t where s2.t.v = public.t.v	1
select public.t.w from t, public.t where s2.t.v = public.t.v	b
select count(*) from public.t, t where s2.t.v = public.t.v	1
select count(*) from u, public.t where s2.u.v = public.t.v	1
select count(*) from t, public.t where t.v = 2	ERROR: 42P09: table reference "t" is ambiguous
create function public.f9() returns bigint language sql begin atomic select count(*) from t, public.t where s2.t.v = public.t.v; end	
create function public.f12() returns bigint language sql begin atomic select count(*) from u, public.t where s2.u.v = public.t.v; end	
create function public.f13() returns bigint language sql return (select count(*) from u, public.t where s2.u.v = public.t.v)	
create function public.f14() returns bigint language sql as 'select count(*) from t, public.t where s2.t.v = public.t.v'	
select public.f14()	1
reset search_path	
select f1(), f2(), f3(), f4(), f9(), f12(), f13()	1|1|1|b|1|1|1
call p1()	
call p2()	
select x from log1	1\n1
set search_path = ''	
select public.f1(), public.f2(), public.f4(), public.f9(), public.f12(), public.f13()	1|1|b|1|1|1
reset search_path	
set search_path = s2, public	
with t as (select 99 as v) select t.v from t	99
with u as (select 1) select count(*) from t, public.t where s2.t.v = public.t.v	1
create view s2.w as select 5 as v	
create view public.w as select 5 as v, 'p' as x	
select public.w.x from s2.w, public.w where s2.w.v = public.w.v	p
create temp table t (v int)	
insert into pg_temp.t values (2), (2), (2)	
select count(*) from t, s2.t where s2.t.v = 2	3
select count(*) from s2.t, pg_temp.t where s2.t.v = 2	3
select count(*) from t, public.t where s2.t.v = public.t.v	ERROR: 42P01: invalid reference to FROM-clause entry for table "t"\nDETAIL: There is an entry for table "t", but it cannot be referenced from this part of the query.
drop table pg_temp.t	
"#;

fn answer(e: &mut Engine, sql: &str) -> String {
    shown(e.execute(sql))
}

/// A statement through the plan cache, as a host's Parse sends it.
fn answer_prepared(e: &mut Engine, sql: &str) -> String {
    let stmt = e.prepare_cached(sql).unwrap();
    shown(e.execute_prepared(stmt, &[]))
}

fn shown(result: Result<QueryResult, spg_engine::EngineError>) -> String {
    match result {
        Ok(QueryResult::Rows { rows, .. }) => (rows.iter())
            .map(|r| {
                (r.values.iter())
                    .map(|v| match v {
                        spg_storage::Value::Null => String::new(),
                        spg_storage::Value::Bool(b) => String::from(if *b { "t" } else { "f" }),
                        // a value of several lines, as rows are
                        v => spg_engine::eval::value_to_text(v).replace('\n', "\\n"),
                    })
                    .collect::<Vec<_>>()
                    .join("|")
            })
            .collect::<Vec<_>>()
            .join("\\n"),
        Ok(_) => String::new(),
        Err(err) => {
            let (code, msg) = spg_engine::sqlstate::error_to_wire(&err);
            let (primary, detail, _) = spg_engine::sqlstate::split_detail_and_hint(&msg);
            let primary = spg_engine::sqlstate::without_table_suffix(&code, primary);
            // the engine's class prefix, which the wire drops
            let primary = primary.trim_start_matches("eval: ");
            let detail = detail.and_then(|d| d.lines().next());
            let detail = detail.map_or(String::new(), |d| format!("\\nDETAIL: {d}"));
            format!("ERROR: {code}: {primary}{detail}")
        }
    }
}

#[test]
fn relations_of_one_bare_name_are_read_apart() {
    let mut e = Engine::new();
    let mut wrong = Vec::new();
    for line in CASES.lines().filter(|l| !l.is_empty()) {
        let (sql, want) = line.split_once('\t').unwrap();
        let got = answer(&mut e, sql);
        if got != want {
            wrong.push(format!("{sql}\n  want {want}\n  got  {got}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

fn setup_s3(e: &mut Engine) {
    for sql in [
        "create schema s2",
        "create schema s3",
        "create table t (v int, w text)",
        "create table s2.t (v int)",
        "create table s3.t (v int)",
        "insert into t values (1, 'a'), (2, 'b')",
        "insert into s2.t values (2), (10)",
        "insert into s3.t values (30)",
    ] {
        assert_eq!(answer(e, sql), "", "{sql}");
    }
}

/// A statement prepared again after the path changed reads the table the
/// new path reaches: PostgreSQL 18.6 counts 2 under `s2, public` and 1
/// under `s3, public`. The plan cache kept the `s2` reading.
#[test]
fn a_cached_statement_reads_the_table_the_current_path_reaches() {
    let mut e = Engine::new();
    setup_s3(&mut e);
    let sql = "select count(*) from t, public.t where public.t.v = 1";
    let prepared = |e: &mut Engine, path: &str| {
        assert_eq!(answer(e, &format!("set search_path = {path}")), "");
        let stmt = e.prepare_cached(sql).unwrap();
        match e.execute_prepared(stmt, &[]) {
            Ok(QueryResult::Rows { rows, .. }) => {
                spg_engine::eval::value_to_text(&rows[0].values[0])
            }
            other => panic!("{other:?}"),
        }
    };
    assert_eq!(prepared(&mut e, "s2, public"), "2");
    assert_eq!(prepared(&mut e, "s3, public"), "1");
    let simple = |e: &mut Engine, path: &str| {
        assert_eq!(answer(e, &format!("set search_path = {path}")), "");
        answer(e, sql)
    };
    assert_eq!(simple(&mut e, "s2, public"), "2");
    assert_eq!(simple(&mut e, "s3, public"), "1");
}

/// A WITH query named like a table the path reaches is read as the query,
/// never as `s2.t`, under `s2, public`, beside `public.t` or `s3.t` under
/// an alias, in a scalar subquery, recursive, and under INSERT and DELETE.
/// Each is materialized, read twice or under DML, so none is inlined
/// before the names are bound; reading `s2.t` (2 rows) would change each
/// answer. Every answer is PostgreSQL 18.6's.
#[test]
fn a_with_query_is_not_the_path_table_of_its_name() {
    let mut e = Engine::new();
    setup_s3(&mut e);
    assert_eq!(answer(&mut e, "set search_path = s2, public"), "");
    assert_eq!(answer(&mut e, "create table log1 (x bigint)"), "");
    let mut wrong = Vec::new();
    for (sql, want) in [
        (
            "with t as materialized (select 99 as v) select count(*), min(x.v) from t, public.t x",
            "2|1",
        ),
        (
            "with t as materialized (select 99 as v) select t.v, x.v from t, s3.t x",
            "99|30",
        ),
        (
            "with t as materialized (select 99 as v) select (select count(*) from t), count(*) from public.t x",
            "1|2",
        ),
        (
            "with t as (select 99 as v) select (select sum(v) from t), sum(x.v) from public.t x",
            "99|3",
        ),
        (
            "with t as (select 99 as v) select a.v + b.v from t a, t b",
            "198",
        ),
        (
            "with recursive t(v) as (select 1 union all select v + 1 from t where v < 3) select count(*), sum(t.v) from t, public.t x",
            "6|12",
        ),
        (
            "with t as materialized (select 99 as v) insert into log1 select count(*) from t, public.t x",
            "",
        ),
        (
            "with t as (select 99 as v) insert into log1 select v from t",
            "",
        ),
        ("select x from log1 order by 1", "2\\n99"),
        (
            "with t as materialized (select 99 as v) delete from log1 where x in (select count(*) from t, public.t x)",
            "",
        ),
        ("select x from log1 order by 1", "99"),
        (
            "with t as (select 99 as v) delete from log1 where x in (select v from t)",
            "",
        ),
        ("select count(*) from log1", "0"),
    ] {
        let got = answer(&mut e, sql);
        if got != want {
            wrong.push(format!("{sql}\n  want {want}\n  got  {got}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// A statement whose names the search path does not decide stays in the
/// plan cache as bound: an aliased upsert reading `excluded`, one fed by a
/// join of schema-written items, and that join alone. `excluded` names no
/// item, and matching it against the aliased `public.u` marked the
/// statement as bound by the path, so it was prepared again on every use.
#[test]
fn a_statement_the_path_does_not_bind_stays_cached() {
    let mut e = Engine::new();
    setup_s3(&mut e);
    assert_eq!(
        answer(&mut e, "create table public.u (id int primary key, v int)"),
        ""
    );
    let mut wrong = Vec::new();
    for (sql, want) in [
        (
            "insert into public.u as x (id, v) values (1, 10) on conflict (id) do update set v = excluded.v + x.v",
            "",
        ),
        (
            "insert into public.u as x (id, v) select a.v, s.v from public.t a join s2.t s on s.v = a.v on conflict (id) do update set v = excluded.v + x.v",
            "",
        ),
        (
            "select a.w, s.v from public.t a join s2.t s on s.v = a.v",
            "b|2",
        ),
    ] {
        for _ in 0..2 {
            let got = answer_prepared(&mut e, sql);
            if got != want {
                wrong.push(format!("{sql}\n  want {want}\n  got  {got}"));
            }
        }
        let plan = e.plan_cache().get_snapshot(sql).unwrap();
        if plan.needs_preprocess {
            wrong.push(format!("{sql}\n  prepared again on each use"));
        }
    }
    let rows = answer(&mut e, "select id, v from public.u order by 1");
    assert_eq!(rows, "1|20\\n2|4");
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// One text under `public, s2`, then `s2, public`, twice over, each answer
/// PostgreSQL 18.6's for the path it runs under. A statement bound under
/// one order was cached and run under the other: `public.t.v` over a
/// path-reached `t` read `s2.t` (`sum` 23 in place of 42P01).
#[test]
fn one_text_under_either_path_order() {
    let mut e = Engine::new();
    for sql in [
        "create schema s2",
        "create schema s3",
        "create table t (v int, w text)",
        "create table s2.t (v int)",
        "create table s3.t (v int)",
        "insert into t values (1, 'a'), (2, 'b')",
        "insert into s2.t values (2), (10), (11)",
        "insert into s3.t values (30), (2), (2)",
    ] {
        assert_eq!(answer(&mut e, sql), "", "{sql}");
    }
    let invalid = "ERROR: 42P01: invalid reference to FROM-clause entry for table \"t\"\\nDETAIL: \
                   There is an entry for table \"t\", but it cannot be referenced from this part \
                   of the query.";
    // each statement, its answer under `public, s2` and under `s2, public`
    let cases = [
        ("select sum(public.t.v) from t", "3", invalid),
        ("select sum(s2.t.v) from t", invalid, "23"),
        (
            "select * from t, s3.t where s3.t.v = 30 order by 1",
            "1|a|30\\n2|b|30",
            "2|30\\n10|30\\n11|30",
        ),
        (
            "select count(*), sum(s2.t.v) from t, s3.t where s3.t.v = 30",
            invalid,
            "3|23",
        ),
        (
            "select count(*), sum(public.t.v) from t, s3.t where s3.t.v = 30",
            "2|3",
            invalid,
        ),
    ];
    let mut wrong = Vec::new();
    for _ in 0..2 {
        for (path, second) in [("public, s2", false), ("s2, public", true)] {
            assert_eq!(answer(&mut e, &format!("set search_path = {path}")), "");
            for (sql, first_want, second_want) in cases {
                let want = if second { second_want } else { first_want };
                for (how, got) in [
                    ("simple", answer(&mut e, sql)),
                    ("prepared", answer_prepared(&mut e, sql)),
                ] {
                    if got != want {
                        wrong.push(format!("{path} {how}: {sql}\n  want {want}\n  got  {got}"));
                    }
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}
