//! 9.2.0 — records ordered and joined as PostgreSQL 18.6 does, in a
//! database with a collation: a record's text fields sort under it inside
//! an aggregate (`array_agg(r ORDER BY r)`, `min(row(t))`), where SPG
//! sorted them by bytes (A B a b against PostgreSQL's a A b B), and a
//! NULL row joins an array of rows as an element (`x || NULL::t` is
//! `{(1,x),NULL}`), where SPG left the array as it was.

use spg_engine::{Engine, QueryResult};

/// Each statement and PostgreSQL 18.6's answer in an `en_US.utf8`
/// database: its rows, columns joined by `|` and rows by `\n`, or its
/// error's SQLSTATE and message.
const CASES: &str = r#"
create table rq (t text)	
insert into rq values ('b'), ('A'), ('a'), ('B')	
select array_agg(rq order by rq) from rq	{(a),(A),(b),(B)}
select array_agg(t order by row(t)) from rq	{a,A,b,B}
select array_agg(t order by row(t) desc) from rq	{B,b,A,a}
select min(row(t)), max(row(t)) from rq	(a)|(B)
select min(rq), max(rq) from rq	(a)|(B)
select array_agg(r order by r) from (values (row('b'::text)), (row('A'::text)), (row('a'::text)), (row('B'::text))) v(r)	{(a),(A),(b),(B)}
select string_agg(t, ',' order by t) from rq	a,A,b,B
select row(t) from rq order by row(t)	(a)\n(A)\n(b)\n(B)
select row('a'::text, 1) < row('B'::text, 1)	t
create type rp as (a int, b text)	
create table rpt (x rp[])	
insert into rpt values (array[row(1, 'x')::rp])	
select x || null::rp, array_length(x || null::rp, 1) from rpt	{"(1,x)",NULL}|2
select null::rp || x, x || null::rp[], x || row(2, 'y')::rp from rpt	{NULL,"(1,x)"}|{"(1,x)"}|{"(1,x)","(2,y)"}
select null::rp[] || null::rp, null::rp || null::rp[]	{NULL}|{NULL}
select array[row(1, 2)] || null::record, null::record || array[row(1, 2)]	{"(1,2)",NULL}|{NULL,"(1,2)"}
"#;

fn answer(e: &mut Engine, sql: &str) -> String {
    match e.execute(sql) {
        Ok(QueryResult::Rows { rows, .. }) => (rows.iter())
            .map(|r| {
                (r.values.iter())
                    .map(|v| match v {
                        spg_storage::Value::Null => String::new(),
                        spg_storage::Value::Bool(b) => String::from(if *b { "t" } else { "f" }),
                        v => spg_engine::eval::value_to_text(v),
                    })
                    .collect::<Vec<_>>()
                    .join("|")
            })
            .collect::<Vec<_>>()
            .join("\\n"),
        Ok(_) => String::new(),
        Err(err) => {
            let (code, msg) = spg_engine::sqlstate::error_to_wire(&err);
            format!("ERROR: {code}: {msg}")
        }
    }
}

#[test]
fn records_order_under_the_database_collation() {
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
