//! 9.2.0 — a query of `pg_class` for one relation (`WHERE c.oid = 't'::regclass`)
//! builds only its row, and `pg_table_is_visible(oid)`, which psql's `\d`
//! and `\dt` call for every row, builds only the row it asks about: each
//! call built the whole of `pg_class` (a `\dt`-shaped query over 32
//! tables took 200 ms against 45 ms now, debug build). A regclass,
//! regtype or regproc argument is looked up by its oid: one off the
//! search path answered `t`. A partition's bound in `relpartbound` is
//! found by its oid once per query: found row by row, it walked the whole
//! oid registry for each (all of `pg_class`: 50 ms against 10 ms now). The
//! answers are PostgreSQL 18.6's.

use spg_engine::{Engine, QueryResult};

/// Each statement and PostgreSQL 18.6's answer: its rows, columns joined
/// by `|` and rows by `\n`, or its error's SQLSTATE and message.
const CASES: &str = r#"
create table pc1 (a int primary key, b text)	
select relname, relkind, relnatts, relhasindex from pg_class where oid = 'pc1'::regclass	pc1|r|2|t
create table pc2 (a int primary key)	
select relname, relkind from pg_class where oid = 'pc2_pkey'::regclass	pc2_pkey|i
create sequence pc3s	
select relname, relkind from pg_class where oid = 'pc3s'::regclass	pc3s|S
create table pc4 (a int)	
create view pc4v as select a from pc4	
select relname, relkind, relnatts from pg_class where oid = 'pc4v'::regclass	pc4v|v|1
create type pc5t as (x int, y text)	
select relname, relkind, relnatts from pg_class where oid = 'pc5t'::regclass	pc5t|c|2
select relname, relkind from pg_class where oid = 'pg_class'::regclass	pg_class|r
create table pc6 (a int)	
select c.relname, n.nspname from pg_class c join pg_namespace n on n.oid = c.relnamespace where c.oid = 'pc6'::regclass	pc6|public
create table pc7 (a int)	
select pg_table_is_visible('pc7'::regclass), pg_table_is_visible('pg_class'::regclass)	t|t
create schema pcs	
create table pcs.pc8 (a int)	
select pg_table_is_visible('pcs.pc8'::regclass)	f
create table pc9 (a int)	
select count(*) from pg_class c where c.oid = 'pc9'::regclass or c.relname = 'pg_class'	2
create table pc10 (a int)	
select relname from pg_class c where c.relname ~ '^pc10$' and pg_table_is_visible(c.oid)	pc10
select pg_table_is_visible('pg_class'::regclass), pg_type_is_visible('int4'::regtype), pg_function_is_visible('now'::regproc), pg_ts_config_is_visible('english'::regconfig)	t|t|t|t
create schema vs	
create type vs.vt as (a int)	
select pg_type_is_visible('vs.vt'::regtype)	f
create schema vs2	
create function vs2.vf() returns int language sql as 'select 1'	
select pg_function_is_visible('vs2.vf'::regproc)	f
create schema vs3	
create table vs3.t (a int)	
set search_path = vs3, public	
select pg_table_is_visible('vs3.t'::regclass)	t
select pg_table_is_visible('information_schema.tables'::regclass), pg_table_is_visible('information_schema.columns'::regclass)	f|f
set search_path = information_schema, public	
select pg_table_is_visible('information_schema.tables'::regclass)	t
reset search_path	
select count(*) from pg_class c where c.relnamespace = 'information_schema'::regnamespace and pg_table_is_visible(c.oid)	0
create table pb1 (k int, v text) partition by range (k)	
create table pb1a partition of pb1 for values from (0) to (10)	
create table pb1b partition of pb1 for values from (10) to (20)	
select relname, relispartition, pg_get_expr(relpartbound, oid) from pg_class where relname like 'pb1%' order by 1	pb1|f|\npb1a|t|FOR VALUES FROM (0) TO (10)\npb1b|t|FOR VALUES FROM (10) TO (20)
create table pb2 (k text) partition by list (k)	
create table pb2a partition of pb2 for values in ('a', 'b')	
create table pb2d partition of pb2 default	
select relname, pg_get_expr(relpartbound, oid) from pg_class where relname like 'pb2%' order by 1	pb2|\npb2a|FOR VALUES IN ('a', 'b')\npb2d|DEFAULT
create table pb3 (a int)	
select relname, relpartbound is null from pg_class where oid = 'pb3'::regclass	pb3|t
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
fn one_relations_row_answers_as_all_of_them_did() {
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
