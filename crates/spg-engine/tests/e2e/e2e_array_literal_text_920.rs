//! 9.2.0 — an array's text read as PostgreSQL 18.6 reads it. SPG turned
//! each byte of a quoted element into a character, so `'{"日本 語"}'` was
//! stored as mojibake (9.1.0 too); kept a backslash in an unquoted element
//! where it escapes the next character; and took `{a,}`, `{,}`, `{a"b"}`
//! and `{a,{b}}`, which PostgreSQL refuses, with its DETAIL. An integer
//! array's elements read before the text fails are read as integers first.

use spg_engine::{Engine, QueryResult};

/// Each statement and PostgreSQL 18.6's answer: its rows, columns joined
/// by `|` and rows by `\n`, or its error's SQLSTATE and message.
const CASES: &str = r#"
select '{a"b"}'::text[]	ERROR: 22P02: malformed array literal: "{a"b"}"\nDETAIL: Incorrectly quoted array element.
select '{"a"b}'::text[]	ERROR: 22P02: malformed array literal: "{"a"b}"\nDETAIL: Incorrectly quoted array element.
select '{"a" ,b}'::text[]	{a,b}
select '{a\"b}'::text[]	{"a\"b"}
select '{a\\b}'::text[]	{"a\\b"}
select '{a\b}'::text[]	{ab}
select '{"a\b"}'::text[]	{ab}
select '{ a , b }'::text[]	{a,b}
select '{"",x}'::text[]	{"",x}
select '{,}'::text[]	ERROR: 22P02: malformed array literal: "{,}"\nDETAIL: Unexpected "," character.
select '{a,}'::text[]	ERROR: 22P02: malformed array literal: "{a,}"\nDETAIL: Unexpected "}" character.
select '{a b}'::text[]	{"a b"}
select '{"a" "b"}'::text[]	ERROR: 22P02: malformed array literal: "{"a" "b"}"\nDETAIL: Incorrectly quoted array element.
select '{NULL,"NULL",null}'::text[]	{NULL,"NULL",NULL}
select '{{a},{b}}'::text[]	{{a},{b}}
select '{a,{b}}'::text[]	ERROR: 22P02: malformed array literal: "{a,{b}}"\nDETAIL: Multidimensional arrays must have sub-arrays with matching dimensions.
select '{"é",ü}'::text[]	{é,ü}
select '{a}x'::text[]	ERROR: 22P02: malformed array literal: "{a}x"\nDETAIL: Junk after closing right brace.
select '{}'::text[]	{}
select '{ }'::text[]	{}
select '{"a\"b"}'::text[]	{"a\"b"}
select '{a"b}'::text[]	ERROR: 22P02: malformed array literal: "{a"b}"\nDETAIL: Incorrectly quoted array element.
select '{"a'::text[]	ERROR: 22P02: malformed array literal: "{"a"\nDETAIL: Unexpected end of input.
select '{a,"b}'::text[]	ERROR: 22P02: malformed array literal: "{a,"b}"\nDETAIL: Unexpected end of input.
select '{\a}'::text[]	{a}
select '{\\}'::text[]	{"\\"}
select '{a"b"}'::int[]	ERROR: 22P02: malformed array literal: "{a"b"}"\nDETAIL: Incorrectly quoted array element.
select '{"a"b}'::int[]	ERROR: 22P02: malformed array literal: "{"a"b}"\nDETAIL: Incorrectly quoted array element.
select '{"a" ,b}'::int[]	ERROR: 22P02: invalid input syntax for type integer: "a"
select '{a\"b}'::int[]	ERROR: 22P02: invalid input syntax for type integer: "a"b"
select '{a\\b}'::int[]	ERROR: 22P02: invalid input syntax for type integer: "a\b"
select '{a\b}'::int[]	ERROR: 22P02: invalid input syntax for type integer: "ab"
select '{"a\b"}'::int[]	ERROR: 22P02: invalid input syntax for type integer: "ab"
select '{ a , b }'::int[]	ERROR: 22P02: invalid input syntax for type integer: "a"
select '{"",x}'::int[]	ERROR: 22P02: invalid input syntax for type integer: ""
select '{,}'::int[]	ERROR: 22P02: malformed array literal: "{,}"\nDETAIL: Unexpected "," character.
select '{a,}'::int[]	ERROR: 22P02: invalid input syntax for type integer: "a"
select '{a b}'::int[]	ERROR: 22P02: invalid input syntax for type integer: "a b"
select '{"a" "b"}'::int[]	ERROR: 22P02: malformed array literal: "{"a" "b"}"\nDETAIL: Incorrectly quoted array element.
select '{NULL,"NULL",null}'::int[]	ERROR: 22P02: invalid input syntax for type integer: "NULL"
select '{{a},{b}}'::int[]	ERROR: 22P02: invalid input syntax for type integer: "a"
select '{a,{b}}'::int[]	ERROR: 22P02: invalid input syntax for type integer: "a"
select '{"é",ü}'::int[]	ERROR: 22P02: invalid input syntax for type integer: "é"
select '{a}x'::int[]	ERROR: 22P02: invalid input syntax for type integer: "a"
select '{}'::int[]	{}
select '{ }'::int[]	{}
select '{"a\"b"}'::int[]	ERROR: 22P02: invalid input syntax for type integer: "a"b"
select '{a"b}'::int[]	ERROR: 22P02: malformed array literal: "{a"b}"\nDETAIL: Incorrectly quoted array element.
select '{"a'::int[]	ERROR: 22P02: malformed array literal: "{"a"\nDETAIL: Unexpected end of input.
select '{a,"b}'::int[]	ERROR: 22P02: invalid input syntax for type integer: "a"
select '{\a}'::int[]	ERROR: 22P02: invalid input syntax for type integer: "a"
select '{\\}'::int[]	ERROR: 22P02: invalid input syntax for type integer: "\"
select '{{a,b},{c,d}}'::text[], '{{1,2},{3,4}}'::int[]	{{a,b},{c,d}}|{{1,2},{3,4}}
select '{ "x" , y }'::varchar[], '{a b, c}'::text[]	{x,y}|{"a b",c}
select '{1,2'::int[]	ERROR: 22P02: malformed array literal: "{1,2"\nDETAIL: Unexpected end of input.
select ' {1} '::int[]	{1}
select '{"\\","\""}'::text[]	{"\\","\""}
select '[0:1]={a,b}'::text[]	[0:1]={a,b}
create table jt (a text[], b int[], c cidr[], d box[])	
insert into jt values ('{"日本 語","a,b",ü}', '{1, 2 ,NULL}', '{"10.0.0.0/8"}', '{(1,1),(0,0);(2,2),(1,1)}')	
select a, a[1], b, c, d from jt	{"日本 語","a,b",ü}|日本 語|{1,2,NULL}|{10.0.0.0/8}|{(1,1),(0,0);(2,2),(1,1)}
select '{1,2,}'::int[]	ERROR: 22P02: malformed array literal: "{1,2,}"\nDETAIL: Unexpected "}" character.
select '{1,2,}'::text[]	ERROR: 22P02: malformed array literal: "{1,2,}"\nDETAIL: Unexpected "}" character.
select '{1,x}'::int[]	ERROR: 22P02: invalid input syntax for type integer: "x"
select '{a{b}}'::text[]	ERROR: 22P02: malformed array literal: "{a{b}}"\nDETAIL: Unexpected "{" character.
select '{a}b}'::text[]	ERROR: 22P02: malformed array literal: "{a}b}"\nDETAIL: Junk after closing right brace.
select '{\NULL}'::text[], ('{\NULL}'::text[])[1] is null	{"NULL"}|f
select '{N\ULL}'::text[], ('{N\ULL}'::text[])[1] is null	{"NULL"}|f
select '{"NULL"}'::text[], ('{"NULL"}'::text[])[1] is null	{"NULL"}|f
select '{a{b}}'::int[]	ERROR: 22P02: malformed array literal: "{a{b}}"\nDETAIL: Unexpected "{" character.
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
fn array_text_is_read_as_postgres_reads_it() {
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
