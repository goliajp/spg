//! 9.2.0 — ranges ordered by their bounds wherever rows are sorted:
//! a sort of ranges that did not come straight from a table compared
//! their debug spelling, so `[10,20)` came before `[2,3)` (VALUES, a
//! derived table, `array_agg(r ORDER BY r)`). `lower` and `upper` of a
//! `tstzrange` are `timestamp with time zone`, which SPG showed without
//! its zone, and `min` / `max` of a range, a multirange or a geometric
//! type do not exist, as in PostgreSQL 18.6, where SPG answered. The
//! answers are PostgreSQL's.

use spg_engine::{Engine, QueryResult};

/// Each statement and PostgreSQL 18.6's answer: its rows, columns joined
/// by `|` and rows by `\n`, or its error's SQLSTATE and message.
const CASES: &str = r#"
select r from (values (int4range(10, 20)), (int4range(2, 3)), (int4range(1, 100)), ('empty'::int4range), (int4range(null, 5))) v(r) order by r	empty\n(,5)\n[1,100)\n[2,3)\n[10,20)
select r from (values (numrange(10.5, 20)), (numrange(2, 3)), (numrange(-1, 0))) v(r) order by r desc	[10.5,20)\n[2,3)\n[-1,0)
select max(r), min(r) from (values (int4range(10, 20)), (int4range(2, 3)), (int4range(9, 100))) v(r)	ERROR: 42883: function max(int4range) does not exist
select array_agg(r order by r) from (values (int4range(10, 20)), (int4range(2, 3))) v(r)	{"[2,3)","[10,20)"}
create table rt (r int4range)	
insert into rt values (int4range(10, 20)), (int4range(2, 3)), (int4range(9, 100))	
select r from rt order by r	[2,3)\n[9,100)\n[10,20)
create table rt2 (r tstzrange)	
insert into rt2 values (tstzrange('2020-01-10', '2020-02-01')), (tstzrange('2020-01-02', '2020-01-03'))	
select distinct r from (values (int4range(1, 3)), (int4range(1, 3, '[)')), (int4range(1, 2, '[]'))) v(r)	[1,3)
create table rz (r tstzrange)	
insert into rz values (tstzrange('2020-01-10', '2020-02-01'))	
select max(j) from (values ('{}'::json)) v(j)	ERROR: 42883: function max(json) does not exist
select min(p) from (values (point(1,2))) v(p)	ERROR: 42883: function min(point) does not exist
select max(r) from (values (int4range(1,2))) v(r)	ERROR: 42883: function max(int4range) does not exist
select max(m) from (values ('{[1,2)}'::int4multirange)) v(m)	ERROR: 42883: function max(int4multirange) does not exist
create table mr (r int4range)	
select max(r) from mr	ERROR: 42883: function max(int4range) does not exist
select max(x) from (values (box '(0,0),(1,1)')) v(x)	ERROR: 42883: function max(box) does not exist
select min(x) from (values (circle '<(0,0),1>')) v(x)	ERROR: 42883: function min(circle) does not exist
select max(x) from (values (tstzrange('2020-01-01', '2020-01-02'))) v(x)	ERROR: 42883: function max(tstzrange) does not exist
select max(x), min(x) from (values (1), (3)) v(x)	3|1
create table rz2 (r tstzrange)	
insert into rz2 values (tstzrange('2020-01-10', '2020-02-01'))	
select lower(r)::text, upper(r)::text, pg_typeof(lower(r)), lower(tstzrange('2020-01-10', '2020-02-01'))::text from rz2	2020-01-10 00:00:00+00|2020-02-01 00:00:00+00|timestamp with time zone|2020-01-10 00:00:00+00
create table rt3 (r tstzrange)	
insert into rt3 values (tstzrange('2020-01-10', '2020-02-01')), (tstzrange('2020-01-02', '2020-01-03'))	
select lower(r)::text from rt3 order by r	2020-01-02 00:00:00+00\n2020-01-10 00:00:00+00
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
fn ranges_sort_by_their_bounds() {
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
