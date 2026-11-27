//! 9.2.0 — a value compared with a subquery's column, `x IN (SELECT c …)`,
//! `(x, y) IN (SELECT …)`, `(x, y) = (SELECT …)`, is refused before any
//! row as PostgreSQL 18.6 refuses the same comparison of two columns:
//! `1 IN (SELECT b …)` over a text column has no `integer = text`. SPG
//! read the text as a number and answered. A constant the subquery
//! selects is text there when nothing types it. The comparisons
//! PostgreSQL accepts answer as before.

use spg_engine::{Engine, QueryResult};

/// Each statement and PostgreSQL 18.6's answer: its rows, columns joined
/// by `|` and rows by `\n`, or its error's SQLSTATE and message.
const CASES: &str = r#"
create table so (a int, b text, v varchar(5), n numeric, g bigint, d date, ts timestamp, u uuid, ch char(3), s smallint, f float8)	
insert into so values (1, '2', 'x', 1, 1, '2020-01-01', '2020-01-01', 'a0eebc99-9c0b-4ef8-bb6d-6bb9bd380a11', 'x', 1, 1)	
select 1 in (select b from so)	ERROR: 42883: operator does not exist: integer = text
select (1, 2) in (select a, b from so)	ERROR: 42883: operator does not exist: integer = text
select (1, 2) = (select a, b from so)	ERROR: 42883: operator does not exist: integer = text
select (1, 2) in (select * from so where false)	ERROR: 42601: subquery has too many columns
select (a, b) in (select 1, 2) from so	ERROR: 42883: operator does not exist: text = integer
select 1 in (select '1')	ERROR: 42883: operator does not exist: integer = text
select 1 in (select null)	ERROR: 42883: operator does not exist: integer = text
select 'a'::text in (select 1)	ERROR: 42883: operator does not exist: text = integer
select 1 not in (select '1')	ERROR: 42883: operator does not exist: integer = text
select (1, 2) < (select 1, '2')	ERROR: 42883: operator does not exist: integer < text
select a in (select a::text from so) from so	ERROR: 42883: operator does not exist: integer = text
select 1 in (select 1.5), 1 in (select 2::bigint), (1, 'x') in (select 1, 'x')	f|f|t
select a in (select g from so), g in (select n from so), v in (select b from so), b in (select v from so), d in (select ts from so), ch in (select b from so), s in (select f from so), (a, b) in (select g, v from so) from so	t|t|f|f|t|f|t|f
create table si (y int, z text)	
insert into si values (1, '2')	
select a in (select y from si where si.z = so.b), b in (select z from si where y = a) from so	t|t
select a in (select so.a from si), a in (select a from si) from so	t|t
create type se as enum ('p', 'q')	
create table sen (e se, t text)	
insert into sen values ('p', 'p')	
select e in (select e from sen), 'p' in (select e from sen) from sen	t|t
create domain sdm as int	
create table sd (d sdm, a int)	
insert into sd values (1, 1)	
select d in (select a from sd), a in (select d from sd) from sd	t|t
select u in (select b from so) from so	ERROR: 42883: operator does not exist: uuid = text
select * from so where (a, b) = (select 1, '2')	1|2|x|1|1|2020-01-01|2020-01-01 00:00:00|a0eebc99-9c0b-4ef8-bb6d-6bb9bd380a11|x  |1|1
"#;

fn answer(e: &mut Engine, sql: &str) -> String {
    match e.execute(sql) {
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
            let detail = detail.and_then(|d| d.lines().next());
            let detail = detail.map_or(String::new(), |d| format!("\\nDETAIL: {d}"));
            format!("ERROR: {code}: {primary}{detail}")
        }
    }
}

#[test]
fn a_subquery_comparison_needs_an_operator() {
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
