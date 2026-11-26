//! 9.2.0 — a cast to `record[]` as PostgreSQL 18.6 takes it: an array of
//! rows kept as it is, an empty array or `'{}'` an empty one, a NULL a
//! NULL that pg_typeof names `record[]`, and text with a row in it or an
//! array of another type refused. SPG said the type did not exist.

use spg_engine::{Engine, QueryResult};

/// Each statement and PostgreSQL 18.6's answer: its rows, columns joined
/// by `|` and rows by `\n`, or its error's SQLSTATE and message.
const CASES: &str = r#"
select '{(1,2)}'::record[]	ERROR: 0A000: input of anonymous composite types is not implemented
select '{}'::record[]	{}
select 1::record[]	ERROR: 42846: cannot cast type integer to record[]
select array_length('{}'::record[], 1)	
select array[]::record[]	{}
select array[1]::record[]	ERROR: 42846: cannot cast type integer to record
select array[row(1,2)]::record[]	{"(1,2)"}
select cardinality(array[row(1,2)]::record[])	1
select null::record[] is null	t
select null::record[]	
select pg_typeof('{}'::record[])	record[]
select pg_typeof(array_agg(r)) from (select row(1,2) r) s	record[]
select pg_typeof(array[]::record[])	record[]
select pg_typeof(array[row(1,2)]::record[])	record[]
select pg_typeof(null::record)	record
select pg_typeof(null::record[])	record[]
select pg_typeof(row(1,2)::record)	record
select x from (select null::record[] x) s	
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
fn a_cast_to_a_record_array_is_taken_as_postgres_takes_it() {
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
