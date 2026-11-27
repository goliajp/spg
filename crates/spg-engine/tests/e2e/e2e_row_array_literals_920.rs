//! 9.2.0 — a string beside an array of rows, as PostgreSQL 18.6 reads
//! it: `x || '{"(2,y)"}'` is an array of the same rows, so `x || 'x'` is
//! a malformed array literal (SPG joined the two as text), and the array
//! is read before its rows, so an anonymous row's array is refused only
//! once it reads. A malformed row in it carries PostgreSQL's DETAIL
//! (`Missing left parenthesis.`, `Too few columns.`), which SPG left out.

use spg_engine::{Engine, QueryResult};

/// Each statement and PostgreSQL 18.6's answer: its rows, columns joined
/// by `|` and rows by `\n`, or its error's SQLSTATE and message.
const CASES: &str = r#"
create type rl as (a int, b text)	
create table rlt (x rl[])	
insert into rlt values (array[row(1, 'x')::rl])	
select x = '{oops}' from rlt	ERROR: 22P02: malformed record literal: "oops"\nDETAIL: Missing left parenthesis.
select x = '{"(1)"}' from rlt	ERROR: 22P02: malformed record literal: "(1)"\nDETAIL: Too few columns.
select x = '{"(1,x,3)"}' from rlt	ERROR: 22P02: malformed record literal: "(1,x,3)"\nDETAIL: Too many columns.
select x = '{"(1,x"}' from rlt	ERROR: 22P02: malformed record literal: "(1,x"\nDETAIL: Unexpected end of input.
select x = '{"(1,x)"}' from rlt	t
select x || '{"(2,y)"}', '{"(0,z)"}' || x, x || '{}' from rlt	{"(1,x)","(2,y)"}|{"(0,z)","(1,x)"}|{"(1,x)"}
select x || '(2,y)' from rlt	ERROR: 22P02: malformed array literal: "(2,y)"\nDETAIL: Array value must start with "{" or dimension information.
select x || '{"(2)"}' from rlt	ERROR: 22P02: malformed record literal: "(2)"\nDETAIL: Too few columns.
select array[row(1, 2)] || 'x'	ERROR: 22P02: malformed array literal: "x"\nDETAIL: Array value must start with "{" or dimension information.
select array[row(1, 2)] || '{"(3,4)"}'	ERROR: 0A000: input of anonymous composite types is not implemented
select '{"(3,4)"}' || array[row(1, 2)]	ERROR: 0A000: input of anonymous composite types is not implemented
select array[row(1, 2)] || '{bad'	ERROR: 22P02: malformed array literal: "{bad"\nDETAIL: Unexpected end of input.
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
fn a_string_beside_an_array_of_rows_is_an_array() {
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
