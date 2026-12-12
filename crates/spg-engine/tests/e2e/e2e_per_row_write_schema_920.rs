//! 9.2.0 — an UPDATE or DELETE whose SET or WHERE calls a function that
//! writes runs row by row, and first reads the rows of its table. The
//! table written with its schema (`s2.d`), or reached through the path
//! beside a same-named `public.d`, is read as written. SPG wrote the
//! table's stored key into the reading query's text and failed with
//! `syntax error at or near "."`. A bare name the path does not reach
//! is no table, though `public` holds one of that name. Every answer is
//! PostgreSQL 18.6's.

use spg_engine::{Engine, QueryResult};

const SETUP: &[&str] = &[
    "create schema s2",
    "create table s2.d (id int primary key, v int)",
    "insert into s2.d values (1,1),(2,2),(3,3),(4,4)",
    "create function public.f_w() returns int language plpgsql as $$begin insert into s2.d values (50 + (select count(*) from s2.d), 0); return 1; end$$",
    "create table s2.log (x int)",
    "create function public.f_l() returns int language plpgsql as $$begin insert into s2.log values (1); return 1; end$$",
];

const S2_ROWS: &str = "select 's2', string_agg(id||':'||v, ',' order by id) from s2.d";

fn shown(result: Result<QueryResult, spg_engine::EngineError>) -> String {
    match result {
        Ok(QueryResult::Rows { rows, .. }) => (rows.iter())
            .map(|r| {
                (r.values.iter())
                    .map(|v| match v {
                        spg_storage::Value::Null => String::new(),
                        v => spg_engine::eval::value_to_text(v),
                    })
                    .collect::<Vec<_>>()
                    .join("|")
            })
            .collect::<Vec<_>>()
            .join("\\n"),
        Ok(_) => String::new(),
        Err(err) => {
            let (code, msg) = spg_engine::sqlstate::error_to_wire(&err);
            format!("ERROR: {code}: {msg}")
        }
    }
}

/// Runs each statement after the setup and compares its answer.
fn run(cases: &[(&str, &str)]) {
    let mut e = Engine::new();
    for sql in SETUP {
        assert_eq!(shown(e.execute(sql)), "", "{sql}");
    }
    let mut wrong = Vec::new();
    for (sql, want) in cases {
        let got = shown(e.execute(sql));
        if got != *want {
            wrong.push(format!("{sql}\n  want {want}\n  got  {got}"));
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn a_schema_written_target_is_read_row_by_row() {
    run(&[
        (
            "update s2.d set v = public.f_w() + 1 where id = 1 returning 'w1', id, v",
            "w1|1|2",
        ),
        (S2_ROWS, "s2|1:2,2:2,3:3,4:4,54:0"),
        (
            "delete from s2.d where id = public.f_l() + 2 returning 'w2', id",
            "w2|3",
        ),
        ("select 'log', count(*) from s2.log", "log|5"),
        (S2_ROWS, "s2|1:2,2:2,4:4,54:0"),
    ]);
}

#[test]
fn a_path_reached_target_is_read_row_by_row() {
    run(&[
        ("set search_path = s2, public", ""),
        (
            "update d set v = public.f_w() + 1 where id = 2 returning 'w3', id, v",
            "w3|2|2",
        ),
        (S2_ROWS, "s2|1:1,2:2,3:3,4:4,54:0"),
    ]);
}

/// `public.d` written beside `s2.d`, which the path reaches first: the
/// rows read are `public.d`'s.
#[test]
fn a_public_target_shadowed_by_the_path_is_read_as_written() {
    run(&[
        ("create table public.d (id int primary key, v int)", ""),
        ("insert into public.d values (1,10),(2,20)", ""),
        ("set search_path = s2, public", ""),
        (
            "update public.d set v = public.f_w() + 1 where id = 1 returning 'w4', id, v",
            "w4|1|2",
        ),
        (
            "select 'pub', string_agg(id||':'||v, ',' order by id) from public.d",
            "pub|1:2,2:20",
        ),
        (S2_ROWS, "s2|1:1,2:2,3:3,4:4,54:0"),
    ]);
}

/// A bare `d` the path does not reach is no table, though `public.d`
/// exists: the rows read are none, and the statement fails as written.
#[test]
fn a_bare_target_the_path_does_not_reach_is_no_table() {
    run(&[
        ("create schema s3", ""),
        ("create table public.d (id int primary key, v int)", ""),
        ("insert into public.d values (1,10),(2,20)", ""),
        ("set search_path = s3", ""),
        (
            "update d set v = public.f_w() where id = 1 returning 'w5', id, v",
            "ERROR: 42P01: relation \"d\" does not exist",
        ),
        (
            "delete from d where id = public.f_l() returning 'w6', id",
            "ERROR: 42P01: relation \"d\" does not exist",
        ),
        ("set search_path = s3, public", ""),
        (
            "update d set v = public.f_w() where id = 1 returning 'w7', id, v",
            "w7|1|1",
        ),
        (
            "select 'pub', string_agg(id||':'||v, ',' order by id) from public.d",
            "pub|1:1,2:20",
        ),
        (S2_ROWS, "s2|1:1,2:2,3:3,4:4,54:0"),
    ]);
}
