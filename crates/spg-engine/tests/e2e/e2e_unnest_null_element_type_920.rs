//! 9.2.0 — the type of an element `unnest` gives, as PostgreSQL 18.6 types
//! it. An array unnested in FROM beside a table (`FROM an, unnest(an.i)`)
//! typed its column text, so a NULL element answered `pg_typeof` text and
//! a varchar or oid one text or integer (9.1.0 too); in a select list a
//! varchar, oid or NULL element took its type from the value it held.

use spg_engine::{Engine, QueryResult};

/// Each statement and PostgreSQL 18.6's answer: its rows, columns joined
/// by `|` and rows by `\n`, or its error's SQLSTATE and message.
const CASES: &str = r#"
create table an (id int, i int[], d date[], v varchar[], o oid[], b bit(2)[])	
insert into an values (1, '{1,NULL}', '{2024-01-02,NULL}', '{a,NULL}', '{5,NULL}', '{01,NULL}')	
select x, pg_typeof(x) from an, unnest(i) x order by x nulls last	1|integer\n|integer
select x, pg_typeof(x) from an cross join lateral unnest(d) x order by x nulls last	2024-01-02|date\n|date
select x, pg_typeof(x) from an, unnest(v) x order by 1 nulls last	a|character varying\n|character varying
select x, pg_typeof(x) from an, unnest(o) x order by 1 nulls last	5|oid\n|oid
select x, pg_typeof(x), n from an, unnest(i) with ordinality t(x, n) order by n	1|integer|1\n|integer|2
select x, pg_typeof(x) from an join unnest(i) x on true order by n nulls last	ERROR: 42703: column "n" does not exist
select x, pg_typeof(x) from an join unnest(i) x on true order by 1 nulls last	1|integer\n|integer
select x, pg_typeof(x) from an, unnest(an.i || 3) x order by 1 nulls last	1|integer\n3|integer\n|integer
select pg_typeof(x) from unnest('{1,NULL}'::int[]) x	integer\ninteger
select pg_typeof(unnest(i)) from an	integer\ninteger
select unnest(d), pg_typeof(unnest(d)) from an	2024-01-02|date\n|date
select pg_typeof(unnest(v)), pg_typeof(unnest(o)) from an	character varying|oid\ncharacter varying|oid
select x::text, pg_typeof(x) from an, unnest(b) x	01|bit\n|bit
select x, pg_typeof(x) from an, lateral unnest(an.o) as u(x)	5|oid\n|oid
select pg_typeof(x), pg_typeof(n) from an, unnest(v) with ordinality u(x, n)	character varying|bigint\ncharacter varying|bigint
select pg_typeof(generate_series(1, 2)) 	integer\ninteger
select pg_typeof(x) from an, generate_series(1, id) x	integer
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
fn an_unnested_element_has_its_arrays_element_type() {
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
