//! 9.2.0 — `unnest` of an argument with no type yet, a bare NULL or a
//! string, as PostgreSQL 18.6 refuses it: unnest takes an array, a
//! tsvector or a multirange and none is preferred, so the call is not
//! unique (42725), in FROM, in a join, under LATERAL and in a select list.
//! SPG answered no rows, or refused a column definition list, or named
//! the argument text. A correlated subquery reads an outer column as a
//! value of that column's type, a NULL too, so `unnest(a)` over a NULL
//! `int[]` is no unknown. A field of a record no type names, one unnest
//! or a scalar subquery gives, is refused as PostgreSQL refuses it
//! (42703); SPG answered the first field.

use spg_engine::{Engine, QueryResult};

/// Each statement and PostgreSQL 18.6's answer: its rows, columns joined
/// by `|` and rows by `\n`, or its error's SQLSTATE and message.
const CASES: &str = r#"
select * from unnest(null) as u(a int)	ERROR: 42725: function unnest(unknown) is not unique
select * from unnest(null)	ERROR: 42725: function unnest(unknown) is not unique
select unnest(null)	ERROR: 42725: function unnest(unknown) is not unique
select * from unnest(null::int[])	
select unnest('{1,2}')	ERROR: 42725: function unnest(unknown) is not unique
select * from unnest('{1,2}')	ERROR: 42725: function unnest(unknown) is not unique
select * from unnest(null, null)	ERROR: 42725: function pg_catalog.unnest(unknown) is not unique
select * from unnest(array[1], null)	ERROR: 42725: function pg_catalog.unnest(unknown) is not unique
select unnest(null) from generate_series(1, 1)	ERROR: 42725: function unnest(unknown) is not unique
select unnest('{1,2}') from generate_series(1, 1)	ERROR: 42725: function unnest(unknown) is not unique
select * from generate_series(1, 1) g, unnest(null) u	ERROR: 42725: function unnest(unknown) is not unique
select * from generate_series(1, 1) g join unnest('{1}') u on true	ERROR: 42725: function unnest(unknown) is not unique
select * from generate_series(1, 1) g, lateral unnest(null) u	ERROR: 42725: function unnest(unknown) is not unique
select * from unnest('{1,2}'::int[]) u	1\n2
select * from unnest(null) with ordinality	ERROR: 42725: function unnest(unknown) is not unique
select x, unnest(null) from (values (1)) v(x)	ERROR: 42725: function unnest(unknown) is not unique
select (unnest(array[row(1,2)])).f1	ERROR: 42703: could not identify column "f1" in record data type
select ((array[row(1,2)])[1]).f1	ERROR: 42703: could not identify column "f1" in record data type
select (row(1,2)).f1	1
select ((array_agg(row(1,2)))[1]).f1	ERROR: 42703: could not identify column "f1" in record data type
select (r).f1 from (select row(1,2) r) s	1
select ((select row(1,2))).f1	ERROR: 42703: could not identify column "f1" in record data type
create type fct as (a int, b text)	
select ((array[row(1,'x')::fct])[1]).b	x
create type fct2 as (a int, b text)	
select (unnest(array[row(1,'x')::fct2])).b	x
create table tz (a int[])	
insert into tz values (array[1,9]), (null), ('{}')	
select a, array(select x from unnest(a) as t(x) where x > 5) from tz order by 1	{}|{}\n{1,9}|{9}\n|{}
create table tz2 (a int, b text)	
insert into tz2 values (null, null), (1, 'x')	
select (select pg_typeof(a)), (select pg_typeof(b)), (select a + 1), (select b || 'y') from tz2 order by a nulls first	integer|text||\ninteger|text|2|xy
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
fn an_unknown_argument_leaves_unnest_ambiguous() {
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
