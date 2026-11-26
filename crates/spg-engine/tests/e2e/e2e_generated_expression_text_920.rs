//! 9.2.0 — a generated column's expression in pg_attrdef and
//! information_schema.columns as PostgreSQL 18.6's pg_get_expr prints it,
//! which pg_dump copies: deparsed over the table's columns as a CHECK is.
//! SPG showed the text as written, `((5)::int)::text` for `(5)::text`
//! and `float8` for `double precision`.

use spg_engine::{Engine, QueryResult};

/// Each statement and PostgreSQL 18.6's answer: its rows, columns joined
/// by `|` and rows by `\n`, or its error's SQLSTATE and message.
const CASES: &str = r#"
create table g0 (a int, b text generated always as ((5::int)::text) stored)	
select pg_get_expr(adbin, adrelid) from pg_attrdef where adrelid = 'g0'::regclass	(5)::text
create table g1 (a int, b text generated always as ((1.5::numeric(4,1))::text) stored)	
select pg_get_expr(adbin, adrelid) from pg_attrdef where adrelid = 'g1'::regclass	(1.5::numeric(4,1))::text
create table g2 (a int, b text generated always as ((5::bigint)::text) stored)	
select pg_get_expr(adbin, adrelid) from pg_attrdef where adrelid = 'g2'::regclass	((5)::bigint)::text
create table g3 (a int, b text generated always as ((1.5::numeric)::text) stored)	
select pg_get_expr(adbin, adrelid) from pg_attrdef where adrelid = 'g3'::regclass	(1.5)::text
create table g4 (a int, b text generated always as ((5::numeric)::text) stored)	
select pg_get_expr(adbin, adrelid) from pg_attrdef where adrelid = 'g4'::regclass	((5)::numeric)::text
create table g5 (a int, b text generated always as ((5::smallint)::text) stored)	
select pg_get_expr(adbin, adrelid) from pg_attrdef where adrelid = 'g5'::regclass	((5)::smallint)::text
create table g6 (a int, b text generated always as (('5'::int)::text) stored)	
select pg_get_expr(adbin, adrelid) from pg_attrdef where adrelid = 'g6'::regclass	(5)::text
create table g7 (a int, b text generated always as ((1.5::float8)::text) stored)	
select pg_get_expr(adbin, adrelid) from pg_attrdef where adrelid = 'g7'::regclass	((1.5)::double precision)::text
create table g8 (a int, b text generated always as ((5::int + 1)::text) stored)	
select pg_get_expr(adbin, adrelid) from pg_attrdef where adrelid = 'g8'::regclass	((5 + 1))::text
create table g0 (a int, b text generated always as ((- '5'::int)::text) stored)	ERROR: 42P07: relation "g0" already exists
create table g1 (a int, b text generated always as ((- 5::int)::text) stored)	ERROR: 42P07: relation "g1" already exists
create table g2 (a int, b text generated always as ((-1.5::numeric(4,1))::text) stored)	ERROR: 42P07: relation "g2" already exists
create table g3 (a int, b text generated always as ((- '1.5'::numeric)::text) stored)	ERROR: 42P07: relation "g3" already exists
create table g5 (a int, b text generated always as ((- '5'::int + 1)::text) stored)	ERROR: 42P07: relation "g5" already exists
create table g6 (a int, b text generated always as ((- (- '5'::int))::text) stored)	ERROR: 42P07: relation "g6" already exists
create table g7 (a int, b text generated always as ((- '1.5'::float8)::text) stored)	ERROR: 42P07: relation "g7" already exists
create table gx (a int, b text, c numeric, d text generated always as (b || 'x') stored, e int generated always as (a * 2 + 1) stored, f numeric generated always as (c * 1.5) stored, g text generated always as (upper(b)) stored, h int generated always as (case when a > 0 then a else 0 end) stored, i boolean generated always as (a is not null and b <> '') stored, j text generated always as (coalesce(b, 'none')) stored, k int generated always as (length(b)) stored)	
select pg_get_expr(adbin, adrelid) from pg_attrdef where adrelid = 'gx'::regclass order by adnum	(b || 'x'::text)\n((a * 2) + 1)\n(c * 1.5)\nupper(b)\n\nCASE\n    WHEN (a > 0) THEN a\n    ELSE 0\nEND\n((a IS NOT NULL) AND (b <> ''::text))\nCOALESCE(b, 'none'::text)\nlength(b)
create table gy (a int, b text, d text generated always as ((5::int)::text || b) stored, e int generated always as (- '5'::int + a) stored, f float8 generated always as (a * 1.5::float8) stored)	
select column_name, generation_expression, column_default from information_schema.columns where table_name = 'gy' order by ordinal_position	a||\nb||\nd|((5)::text || b)|\ne|((- 5) + a)|\nf|((a)::double precision * (1.5)::double precision)|
insert into gx (a, b, c) values (3, 'ab', 2), (null, '', null)	
select d, e, f, g, h, i, j, k from gx order by a nulls last	abx|7|3.0|AB|3|t|ab|2\nx||||0|f||0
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
            let detail = detail.and_then(|d| d.lines().next());
            let detail = detail.map_or(String::new(), |d| format!("\\nDETAIL: {d}"));
            format!("ERROR: {code}: {primary}{detail}")
        }
    }
}

#[test]
fn a_generated_expression_prints_as_postgres_deparses_it() {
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
