//! 9.2.0 — a query of `pg_attribute` that asks for one relation's
//! columns (`WHERE attrelid = 't'::regclass`, how psql and drivers ask)
//! builds only that relation's rows: it built every relation's, about
//! fifteen times the cost (25.8 ms against 1.7 ms a query, debug build).
//! The answers are PostgreSQL 18.6's, for a table, a view, a composite
//! type, a built-in relation, a join, an outer join, a second reference
//! to the view and a filter that names two relations.

use spg_engine::{Engine, QueryResult};

/// Each statement and PostgreSQL 18.6's answer: its rows, columns joined
/// by `|` and rows by `\n`, or its error's SQLSTATE and message.
const CASES: &str = r#"
create table pa1 (a int primary key, b text default 'x', c numeric(5,2))	
create view pa1v as select a, b from pa1	
create type pa1t as (x int, y text)	
select attname, atttypid::regtype, attnum, attnotnull, atthasdef from pg_attribute where attrelid = 'pa1'::regclass order by attnum	tableoid|oid|-6|t|f\ncmax|cid|-5|t|f\nxmax|xid|-4|t|f\ncmin|cid|-3|t|f\nxmin|xid|-2|t|f\nctid|tid|-1|t|f\na|integer|1|t|f\nb|text|2|f|t\nc|numeric|3|f|f
create table pa2 (a int, b text)	
select a.attname, c.relname from pg_attribute a join pg_class c on c.oid = a.attrelid where a.attrelid = 'pa2'::regclass and a.attnum > 0 order by 1	a|pa2\nb|pa2
create table pa3 (a int, b text)	
select c.relname, a.attname from pg_class c left join pg_attribute a on a.attrelid = c.oid and a.attnum = 1 where a.attrelid = 'pa3'::regclass	pa3|a
create table pa4 (a int, b text)	
create view pa4v as select a from pa4	
select attname from pg_attribute where attrelid = 'pa4v'::regclass	a
create type pa5t as (x int, y text)	
select attname from pg_attribute where attrelid = (select typrelid from pg_type where typname = 'pa5t') order by attnum	x\ny
create type pa6t as (x int, y text)	
select attname from pg_attribute where attrelid = 'pa6t'::regclass order by attnum	x\ny
select count(*) from pg_attribute where attrelid = 'pg_class'::regclass	40
create table pa7 (a int, b text)	
select count(*) from pg_attribute where attrelid = 'pa7'::regclass and attnum > 0 and exists (select 1 from pg_attribute b where b.attrelid = 'pg_class'::regclass)	2
create table pa8 (a int, b text)	
select attname from pg_attribute where attrelid = 'pa8'::regclass::oid::text::oid order by attnum	tableoid\ncmax\nxmax\ncmin\nxmin\nctid\na\nb
create table pa9 (a int, b text)	
select count(*) from pg_attribute where attrelid = 'pa9'::regclass or attrelid = 'pg_class'::regclass	48
create table pa10 (a int, b text)	
select count(*) > 100 from pg_attribute	t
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
fn one_relations_columns_answer_as_all_of_them_did() {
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
