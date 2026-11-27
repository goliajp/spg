//! 9.2.0 — `unnest` of an array of rows in FROM, as PostgreSQL 18.6
//! expands it: a row type's elements give its fields as the item's columns
//! (`u.b`), an anonymous record's need a column definition list, which
//! names and types them and must match the rows it is given. SPG gave one
//! column of whole rows and refused a column definition list as a syntax
//! error.

use spg_engine::{Engine, QueryResult};

/// Each statement and PostgreSQL 18.6's answer: its rows, columns joined
/// by `|` and rows by `\n`, or its error's SQLSTATE and message.
const CASES: &str = r#"
create table rt (a int, b text)	
insert into rt values (1,'x')	
select pg_typeof(array(select rt from rt))	rt[]
select array(select rt from rt)	{"(1,x)"}
select pg_typeof(array_agg(rt)), array_agg(rt) from rt	rt[]|{"(1,x)"}
select pg_typeof(array[rt]), array[rt] from rt	rt[]|{"(1,x)"}
select (array(select rt from rt))[1]	(1,x)
select ((array(select rt from rt))[1]).b	x
select u from unnest(array(select rt from rt)) u	(1,x)
select u.b from unnest(array(select rt from rt)) u	x
select * from unnest(array[row(1,'x'::text)]) as u(a int, b text)	1|x
select u.b, u from unnest(array[row(1,'x'::text), null]) as u(a int, b text)	x|(1,x)\n|(,)
select * from unnest(array[row(1,'x'::text)]) as u(a int)	ERROR: 42804: function return row and query-specified return row do not match\nDETAIL: Returned row contains 2 attributes, but query expects 1.
select * from unnest(array[row(1,'x'::text)]) as u(a int, b text, c int)	ERROR: 42804: function return row and query-specified return row do not match\nDETAIL: Returned row contains 2 attributes, but query expects 3.
select * from unnest(array[1,2]) as u(a int)	ERROR: 42601: a column definition list is only allowed for functions returning "record"
select * from unnest(array[row(1.5,'x'::text)]) as u(a int, b text)	ERROR: 42804: function return row and query-specified return row do not match\nDETAIL: Returned type numeric at ordinal position 1, but query expects integer.
select * from unnest(array[row(1,'x'::text)]) with ordinality as u(a int, b text)	ERROR: 42601: WITH ORDINALITY cannot be used with a column definition list
select * from unnest(array[row(1,'x'::varchar)]) as u(a int, b text)	1|x
select a + 1, b from unnest(array[row(1,'x'::text), row(2,'y'::text)]) as (a int, b text) order by a	2|x\n3|y
select u from unnest(array(select row(1,2))) u	ERROR: 42601: a column definition list is required for functions returning "record"
select * from unnest(array[row(1,2)])	ERROR: 42601: a column definition list is required for functions returning "record"
select * from unnest(array[row(1,2)]) as u(a int, b int)	1|2
select u from unnest(array[row(1,2)]) u	ERROR: 42601: a column definition list is required for functions returning "record"
select unnest(array[row(1,2)])	(1,2)
select x from unnest(array[row(1,2)]::record[]) x	ERROR: 42601: a column definition list is required for functions returning "record"
create type ct as (a int, b text)	
select pg_typeof(row(1,'a')::ct), pg_typeof(array[row(1,'a')::ct]), pg_typeof(array(select row(1,'a')::ct)), pg_typeof(array_agg(row(1,'a')::ct)), pg_typeof((array(select row(1,'a')::ct))[1])	ct|ct[]|ct[]|ct[]|ct
select u.b from unnest(array(select row(1,'a')::ct)) u	a
select u.b from unnest(array[row(1,'a')::ct]) u	a
select to_json(array(select row(1,'a')::ct))	[{"a":1,"b":"a"}]
select to_json(array(select x from (select row(1,'a')::ct x) s))	[{"a":1,"b":"a"}]
select to_json((select array_agg(z) from (select row(1,'a')::ct) as w(z)))	[{"a":1,"b":"a"}]
create table tt (c ct)	
insert into tt values (row(1,'a'))	
select pg_typeof(array(select c from tt)), pg_typeof(array_agg(c)) from tt	ct[]|ct[]
create view uv as select * from unnest(array[row(1,'x'::text)]) as u(a int, b text)	
select b from uv	x
select pg_get_viewdef('uv')	 SELECT a,\n    b\n   FROM unnest(ARRAY[ROW(1, 'x'::text)]) u(a integer, b text);
create view cv as select * from unnest(array(select row(1,'a')::ct)) u	
select b from cv	a
create function rf() returns setof record language sql as $$ select 1, 'x'::text $$	
create view rfv as select * from rf() as t(a int, b text)	
select a, b from rfv	1|x
create table re (a int, b text)	
select pg_typeof(array(select re from re)), array(select re from re), cardinality(array(select re from re)), array(select re from re) is null	re[]|{}|0|f
select pg_typeof(array(select row(1,'a')::ct where false)), array(select row(1,'a')::ct where false)	ct[]|{}
create view cv1 as select to_json(array(select row(1,'a')::ct)) j	
select * from cv1	[{"a":1,"b":"a"}]
create view cv3 as select to_json((select row(1,'a')::ct)) j	
select * from cv3	{"a":1,"b":"a"}
select * from cv	1|a
select pg_typeof(unnest(array[row(1,'a')::ct]))	ct
select (unnest(array[row(1,'a')::ct])).b	a
select * from unnest(array[row(1,'x'::text)]) as u(a int, b varchar)	1|x
select * from unnest(array[row(1,'x'::text)]) as u(a int, b varchar(1))	1|x
select * from unnest(array[row(1,'x'::text)]) as u(a bigint, b text)	ERROR: 42804: function return row and query-specified return row do not match\nDETAIL: Returned type integer at ordinal position 1, but query expects bigint.
select * from unnest((select array[1,2])) as u(a int)	ERROR: 42601: a column definition list is only allowed for functions returning "record"
select * from unnest(case when true then array[1,2] end) as u(a int)	ERROR: 42601: a column definition list is only allowed for functions returning "record"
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
fn an_array_of_rows_unnests_as_postgres_expands_it() {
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
