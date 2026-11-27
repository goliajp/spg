//! 9.2.0 — a WITH query read in place, as PostgreSQL 18.6 reads one that
//! is not recursive, is a SELECT, is not written MATERIALIZED, calls
//! nothing volatile, and is read once or written NOT MATERIALIZED: only
//! what the query asks of it is computed, so `WITH c AS (SELECT 1/0 x)
//! SELECT 1 WHERE EXISTS (SELECT * FROM c)` is 1. An EXISTS subquery's
//! FROM subquery computes no output the EXISTS does not read. SPG ran
//! every WITH query first and raised what PostgreSQL never evaluates.

use spg_engine::{Engine, QueryResult};

/// Each statement and PostgreSQL 18.6's answer: its rows, columns joined
/// by `|` and rows by `\n`, or its error's SQLSTATE and message.
const CASES: &str = r#"
select 1 where exists (select 1/0)	1
select 1 where exists (select 1/0 from generate_series(1,2))	1
select 1 where exists (select * from (select 1/0 x) s)	1
with c as (select 1/0 x) select 1 where exists (select * from c)	1
with c as (select 1/0 x) select 1 where exists (select x from c)	1
with c as materialized (select 1/0 x) select 1 where exists (select * from c)	ERROR: 22012: division by zero
with c as (select 1/0 x) select 1 from c limit 0	
with c as (select random() r) select count(*) from c a, c b where a.r = b.r	1
with a as (select 1 x), b as (select x + 1 y from a) select * from b	2
with c(p, q) as (select 1, 2) select q, p from c	2|1
create table w1 (x int)	
insert into w1 values (5)	
with w1 as (select 7 x) select * from w1, public.w1 t	7|5
with c as (select 3 x) select (select x from c) + 1	4
with c as (select g from generate_series(1, 5) g order by g desc limit 2) select * from c	5\n4
with c as (select 1 x) select * from c union all select * from c	1\n1
with recursive r(n) as (select 1 union all select n + 1 from r where n < 3) select * from r	1\n2\n3
with c as (select 1 x) select * from (with c as (select 2 x) select * from c) s, c	2|1
with c as (select 1/0 x) select count(*) from c	1
with c as (select random() r) select count(*) from c where r < 2	1
with c as (select 1 x) select c.x, cc.x from c, c cc	1|1
with c as (select 1 x) select * from c t(z)	1
with c as not materialized (select 1/0 x) select 1 from c a, c b limit 0	
with c as (select 1/0 x) select 1 from c a, c b limit 0	ERROR: 22012: division by zero
with c as (select 1 x) select * from (with c as (select 2 x) select * from c) s	2
with c as (select random() r, 1/0 x) select 1 where exists (select * from c)	ERROR: 22012: division by zero
with recursive c as (select 1/0 x) select 1 where exists (select * from c)	1
with recursive r(n) as (select 1/0 union all select n + 1 from r where n < 3) select 1 where exists (select * from r)	ERROR: 22012: division by zero
with recursive r(n) as not materialized (select 1 union all select n + 1 from r where n < 3) select * from r	1\n2\n3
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
fn a_with_query_is_read_in_place() {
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
