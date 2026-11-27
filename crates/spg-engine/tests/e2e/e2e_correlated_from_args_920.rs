//! 9.2.0 — a subquery that reads a column of the row outside it, written
//! with its qualifier (`unnest(t.e)`, `generate_series(1, t.n)`), gets the
//! column's value as a value of the column's type, so a NULL is still an
//! array and `unnest` is not ambiguous (psql's `\d+` of a view and
//! pg_dump 18.7 both read `unnest(tc.reloptions)` over a NULL); and a
//! subquery whose FROM function reads the outer row is evaluated for each
//! row, where its first answer was reused for every row, while one whose
//! LATERAL item reads only the items beside it is still evaluated once.
//! The answers are PostgreSQL 18.6's.

use spg_engine::{Engine, QueryResult};

/// Each statement and PostgreSQL's answer: its rows, columns joined by `|`
/// and rows by `\n`, or its error's SQLSTATE and message.
const CASES: &str = r#"
select pg_catalog.array_to_string(c.reloptions || array(select 'toast.' || x from pg_catalog.unnest(tc.reloptions) x), ', ') from pg_catalog.pg_class c left join pg_catalog.pg_class tc on (c.reltoastrelid = tc.oid) where c.oid = '1259'	
select c.reloptions || array(select 'toast.' || x from pg_catalog.unnest(tc.reloptions) x) from pg_catalog.pg_class c left join pg_catalog.pg_class tc on (c.reltoastrelid = tc.oid) where c.oid = '1259'	{}
select array(select 'toast.' || x from pg_catalog.unnest(tc.reloptions) x) from pg_catalog.pg_class c left join pg_catalog.pg_class tc on (c.reltoastrelid = tc.oid) where c.oid = '1259'	{}
select array(select 'toast.' || x from pg_catalog.unnest(tc.reloptions) x) from pg_catalog.pg_class c left join pg_catalog.pg_class tc on (c.reltoastrelid = tc.oid) where c.oid = 1259	{}
select (select x from unnest(tc.reloptions) x limit 1) from pg_class c left join pg_class tc on (c.reltoastrelid = tc.oid) where c.oid = 1259	
select (select x from unnest(tc.reloptions) x limit 1) from pg_class c join pg_class tc on (c.oid = tc.oid) where c.oid = 1259	
create table un3 (a text[])	
insert into un3 values (null)	
select (select count(*) from unnest(t.a) x) from un3 t	0
create table un4 (a text[])	
insert into un4 values (null)	
select (select count(*) from unnest(t2.a) x) from un4 t left join un4 t2 on true	0
create table u5 (a int, b numeric, c timestamptz, d jsonb, e int[])	
insert into u5 values (null, null, null, null, null)	
select (select pg_typeof(t.a)), (select pg_typeof(t.b)), (select pg_typeof(t.c)), (select pg_typeof(t.d)), (select pg_typeof(t.e)) from u5 t	integer|numeric|timestamp with time zone|jsonb|integer[]
create table u6 (a int, e int[])	
insert into u6 values (null, null), (1, array[1,2])	
select (select count(*) from unnest(t.e)), (select coalesce(t.a, 0) + 1) from u6 t order by t.a nulls first	0|1\n2|2
create table u7 (d jsonb)	
insert into u7 values (null)	
select (select count(*) from jsonb_each(t.d)) from u7 t	0
create table u8 (a int)	
insert into u8 values (null), (2)	
select a, exists (select 1 where t.a is null) from u8 t order by a nulls first	|t\n2|f
create table u61 (a int, e int[])	
insert into u61 values (1, array[1,2])	
select (select count(*) from unnest(t.e)) from u61 t	2
create table u62 (a int, e int[])	
insert into u62 values (null, null), (1, array[1,2])	
select (select count(*) from unnest(t.e)) from u62 t order by t.a nulls first	0\n2
create table u63 (a int, e int[])	
insert into u63 values (null, null), (1, array[1,2])	
select (select count(*) from unnest(t.e)), (select coalesce(t.a, 0) + 1) from u63 t order by t.a nulls first	0|1\n2|2
create table u64 (a int, e int[])	
insert into u64 values (null, null), (1, array[1,2])	
select (select count(*) from unnest(e)), (select coalesce(a, 0) + 1) from u64 t order by t.a nulls first	0|1\n2|2
create table u71 (a int, e int[])	
insert into u71 values (1, array[1]), (2, array[1,2,3])	
select a, (select count(*) from unnest(t.e)) from u71 t order by a	1|1\n2|3
create table u72 (n int)	
insert into u72 values (1), (4)	
select n, (select count(*) from generate_series(1, t.n)) from u72 t order by n	1|1\n4|4
create table u73 (d jsonb)	
insert into u73 values ('{"a":1}'), ('{"a":1,"b":2}')	
select (select count(*) from jsonb_each(t.d)) from u73 t order by 1	1\n2
create table u74 (n int)	
insert into u74 values (1), (3)	
select n, exists (select 1 from generate_series(1, t.n) g where g = 2) from u74 t order by n	1|f\n3|t
create view u8v as select 1 as x	
SELECT c.relchecks, c.relkind, c.relhasindex, c.relhasrules, c.relhastriggers, c.relrowsecurity, c.relforcerowsecurity, false AS relhasoids, c.relispartition, pg_catalog.array_to_string(c.reloptions || array(select 'toast.' || x from pg_catalog.unnest(tc.reloptions) x), ', '), c.relpersistence FROM pg_catalog.pg_class c LEFT JOIN pg_catalog.pg_class tc ON (c.reltoastrelid = tc.oid) WHERE c.oid = 'u8v'::regclass	0|v|f|t|f|f|f|f|f||p
create table u9 (a int, e int[])	
insert into u9 values (1, array[1]), (2, array[1,2,3])	
select a, (select count(*) from unnest(array[1,2]) x, lateral unnest(t.e) y) from u9 t order by a	1|2\n2|6
SELECT (SELECT max(p) FROM unnest(to_tsvector('simple','a b a')) t, unnest(t.positions) p)	3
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
fn a_qualified_outer_column_keeps_its_type_and_its_row() {
    let mut e = Engine::new();
    e.declare_database_collation("en_US.UTF-8").unwrap();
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
