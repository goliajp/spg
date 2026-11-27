//! 9.2.0 — columns of one FROM item that share a name, as PostgreSQL 18.6
//! reads them: `*` gives each its own value, and a bare reference to the
//! name is ambiguous (42702). A several-array `unnest` names each array's
//! column `unnest` and gives a row type's array its fields; a column list
//! may name two columns alike. SPG answered the first column's value for
//! every column of the name (9.1.0 the same), and refused a row type's
//! array among several.

use spg_engine::{Engine, QueryResult};

/// Each statement and PostgreSQL 18.6's answer: its rows, columns joined
/// by `|` and rows by `\n`, or its error's SQLSTATE and message.
const CASES: &str = r#"
select * from unnest(array[1,2], array['x'])	1|x\n2|
select * from unnest(array[1,2], array['x']) with ordinality	1|x|1\n2||2
select u.* from unnest(array[1,2], array['x']) u	1|x\n2|
select * from generate_series(1,1) g, unnest(array[1,2], array['x']) u	1|1|x\n1|2|
select * from (select 1 a, 2 a) s	1|2
select * from (values (1, 2)) v(a, a)	1|2
select * from unnest(array[1,2], array['x']) as u(a, a)	1|x\n2|
select * from rows from (unnest(array[1,2]), unnest(array['x']))	1|x\n2|
select unnest, ordinality from unnest(array[1,2]) with ordinality	1|1\n2|2
select * from (select 1 a, 2 a offset 0) s	1|2
select * from (select 1 a, 2 a order by 1) s	1|2
select s.* from (select 1 a, 2 a) s	1|2
select * from (select 1 a, 2 a) s, generate_series(1,1) g	1|2|1
select * from (select x a, x + 1 a from generate_series(1,2) x) s	1|2\n2|3
with c as (select 1 a, 2 a) select * from c	1|2
select * from (select 1, 2) s	1|2
select * from (select 1 a, 2 a) s where true	1|2
select count(*) from (select 1 a, 2 a) s	1
select a from (values (1, 2)) v(a, a)	ERROR: 42702: column reference "a" is ambiguous
select unnest from unnest(array[1], array[2])	ERROR: 42702: column reference "unnest" is ambiguous
select u.unnest from unnest(array[1], array[2]) u	ERROR: 42702: column reference "unnest" is ambiguous
select * from generate_series(1,2) g, lateral unnest(array[g], array['x']) u	1|1|x\n2|2|x
select * from (values (1)) t(x) join unnest(array[1], array[5]) u on true	1|1|5
select * from (values (1)) t(x), lateral (values (x, x+1)) v(a, a)	1|1|2
select * from jsonb_each('{"k":1}') as j(a, a)	k|1
select * from rows from (unnest(array[1,2]), unnest(array['x'])) r(a, a)	1|x\n2|
select * from unnest(array[1,2], array['x']) with ordinality as u(a, a, a)	1|x|1\n2||2
select count(*), max(unnest) from unnest(array[1], array[2])	ERROR: 42702: column reference "unnest" is ambiguous
with c(a, a) as (select 1, 2) select * from c	1|2
select * from (select 1, 2) s(a, a)	1|2
select * from generate_series(1,1) g, lateral (select g, g + 1) s(a, a)	1|1|2
select * from generate_series(1,2) with ordinality as g(a, a)	1|1\n2|2
select * from jsonb_each_text('{"k":"v"}') j(a, a)	k|v
select * from json_to_record('{"a":1,"b":2}') as r(a int, a2 int)	1|
select * from (select 1 x) a join (select 2 x) b using (x)	
select * from (select 1 x, 2 y) a, (select 3 x, 4 y) b	1|2|3|4
select * from (select 1 x, 2 y) a natural full join (select 1 x, 4 y) b	1|2\n1|4
create type cp as (a int, b text)	
select * from unnest(array[row(1,'a')::cp], array[1]) u	1|a|1
select * from unnest(array[row(1,'a')::cp, row(2,'b')::cp], array[1])	1|a|1\n2|b|
select u.b, u.unnest from unnest(array[row(1,'a')::cp], array[1]) u	a|1
select * from unnest(array[1], array[row(1,'a')::cp]) u(x, y, z)	1|1|a
select * from generate_series(1,1) g, unnest(array[row(1,'a')::cp], array[7]) u	1|1|a|7
select * from unnest(array[row(1,2)], array[1]) u	ERROR: 42601: a column definition list is required for functions returning "record"
select t.x, u.b, u.unnest from (values (1)) t(x) join unnest(array[row(1,'a')::cp], array[5]) u on true	1|a|5
select * from generate_series(1,1) g, lateral unnest(array[row(g,'a')::cp], array[g]) u	1|1|a|1
select u.b from generate_series(1,1) g, lateral unnest(array[row(g,'a')::cp], array[g]) u	a
select unnest from unnest(array[row(1,'a')::cp], array[1], array[2])	ERROR: 42702: column reference "unnest" is ambiguous
select b from unnest(array[row(1,'a')::cp], array[1], array[2])	a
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
fn columns_of_one_name_are_read_apart() {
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
