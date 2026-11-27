//! 9.2.0 — a relation renamed by a column list, `FROM t AS x(a)`, as
//! PostgreSQL 18.6 reads its whole row: `row_to_json(x)` names the table's
//! columns, as its row type does, while `(x).a` and `(x).*` read the
//! columns under their new names; its system columns stay readable.
//! `(x).*` of a derived table or a WITH query, which SPG refused (`type
//! unknown is not composite`), is `x.*`.

use spg_engine::{Engine, QueryResult};

/// Each statement and PostgreSQL 18.6's answer: its rows, columns joined
/// by `|` and rows by `\n`, or its error's SQLSTATE and message.
const CASES: &str = r#"
create table w1 (x int, y int)	
insert into w1 values (1, 2)	
select row_to_json(t) from w1 t(p)	{"x":1,"y":2}
select row_to_json(t), t from w1 t(p, q)	{"x":1,"y":2}|(1,2)
select to_jsonb(t), t.* from w1 t(p)	{"x": 1, "y": 2}|1|2
select row_to_json(t), row_to_json(u) from w1 t(p) join (select 1 a) u(b) on true	{"x":1,"y":2}|{"b":1}
select row_to_json(t) from w1 t(p) join w1 u(q) on true	{"x":1,"y":2}
select row_to_json(u), u is null from w1 t(p) left join w1 u(q) on false	|t
select row_to_json(t) from (select 1 x, 2 y) t(p)	{"p":1,"y":2}
select row_to_json(t) from (select * from w1) t(p)	{"p":1,"y":2}
select (t).p, (t).y from w1 t(p)	1|2
select (t).x from w1 t(p)	ERROR: 42703: column t.x does not exist
select (t).p, (t).y, (u).x from w1 t(p) join w1 u on true	1|2|1
select (t).* from w1 t(p)	1|2
select (t).*, (u).x from w1 t(p) join w1 u on true	1|2|1
select (t).* from (select 1 a, 2 b) t(c)	1|2
select (t).* from (select 1 a, 2 b) t	1|2
with w as (select 1 a) select (w).* from w	1
select (t).* from (select 1 t) t	ERROR: 42809: type integer is not composite
select t.ctid, t.xmin = t.xmin, t.tableoid = 'w1'::regclass from w1 t(p, q)	(0,1)|t|t
select ctid from w1 t(p, q)	(0,1)
select t.ctid, p from w1 t(p) where p > 0 order by p	(0,1)|1
select count(*) from w1 t(p) where t.xmin is not null	1
select ctid from w1 t(p, q) group by ctid	(0,1)
explain (costs off) select * from w1 t(p)	Seq Scan on w1 t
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
fn a_renamed_relation_keeps_its_row_type() {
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

/// `(x).*` is labelled as `x.*` is.
#[test]
fn a_row_star_takes_the_items_column_names() {
    let mut e = Engine::new();
    e.execute("create table w2 (x int, y int)").unwrap();
    for (sql, want) in [
        ("select (t).* from w2 t(p)", ["p", "y"]),
        ("select (t).* from (select 1 a, 2 b) t(c)", ["c", "b"]),
    ] {
        let Ok(QueryResult::Rows { columns, .. }) = e.execute(sql) else {
            panic!("{sql}");
        };
        let names: Vec<&str> = columns.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, want, "{sql}");
    }
}
