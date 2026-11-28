//! 9.2.0 — an array filled from JSON, as PostgreSQL 18.6 fills one: a
//! composite column's array field reads back as its array, and
//! `json_populate_record` and `json_to_record` take a JSON array element by
//! element, the first element fixing how many dimensions there are, with
//! PostgreSQL's errors for an array of the wrong shape or a value that is no
//! array. SPG read the field back as JSON (`("[1,2]",q)`, `(f).x[1]` the
//! second element), refused every JSON array in `json_populate_record`, and
//! answered mis-shaped arrays with array-literal errors.

use spg_engine::Engine;

use crate::e2e_system_indexes_920::answer;

/// Each statement and PostgreSQL's answer, as in the system index cases.
const CASES: &str = r#"
CREATE TYPE pt AS (x int[], y text, z text[], w numeric[])	
CREATE TABLE tp (f pt)	
INSERT INTO tp VALUES (ROW('{1,2}', 'q', '{"a b",NULL}', '{1.50}')), ('("{3,4}",r,{},)')	
SELECT f, (f).x, (f).x[1], (f).z, array_length((f).x, 1), (f).w FROM tp ORDER BY (f).y	("{1,2}",q,"{""a b"",NULL}",{1.50})|{1,2}|1|{"a b",NULL}|2|{1.50}\n("{3,4}",r,{},)|{3,4}|3|{}|2|
CREATE TYPE pq1 AS (a int[], b text[], c bool[], d int[], e numeric[], f json, g jsonb[])	
SELECT json_populate_record(null::pq1, '{"a":[1,null,3],"b":["x y","q\"z",null,"NULL","",{"k":1}],"c":[true,false],"d":[[1,2],[3,4]],"e":[1.50,2e3],"f":[1,2],"g":[{"k":1},[2]]}')	("{1,NULL,3}","{""x y"",""q\\""z"",NULL,""NULL"","""",""{\\""k\\"":1}""}","{t,f}","{{1,2},{3,4}}","{1.50,2000}","[1,2]","{""{\\""k\\"": 1}"",[2]}")
CREATE TYPE pq2 AS (a int[], b bool[])	
SELECT json_populate_record(null::pq2, '{"a":"{5,6}"}'), jsonb_populate_record(null::pq2, '{"a":[[]]}'), (json_populate_record(null::pq2, '{"a":[7,8]}')).a[2]	("{5,6}",)|({},)|8
CREATE TYPE pq3 AS (a int[], b bool[])	
SELECT json_populate_record(null::pq3, '{"a":[[1],2]}')	ERROR: 22P02: expected JSON array
CREATE TYPE pq4 AS (a int[], b bool[])	
SELECT jsonb_populate_record(null::pq4, '{"a":5}')	ERROR: 22P02: expected JSON array
CREATE TYPE pq5 AS (a int[], b bool[])	
SELECT json_populate_record(null::pq5, '{"a":[[1,2],[3]]}')	ERROR: 22P02: malformed JSON array\nDETAIL: Multidimensional arrays must have sub-arrays with matching dimensions.
CREATE TYPE pq6 AS (a int[], b bool[])	
SELECT * FROM json_populate_record(null::pq6, '{"a":[1,2],"b":[true]}')	{1,2}|{t}
SELECT * FROM json_to_record('{"c":5}') AS t(c int[])	ERROR: 22P02: expected JSON array
SELECT * FROM json_to_record('{"c":[[[1]],[2]]}') AS t(c int[])	ERROR: 22P02: expected JSON array
SELECT * FROM jsonb_to_record('{"c":[[1],5]}') AS t(c int[])	ERROR: 22P02: expected JSON array
SELECT * FROM json_to_record('{"c":[[1,2],[3]]}') AS t(c int[])	ERROR: 22P02: malformed JSON array\nDETAIL: Multidimensional arrays must have sub-arrays with matching dimensions.
SELECT * FROM json_to_record('{"c":[[],[]]}') AS t(c int[])	{}
SELECT * FROM json_to_record('{"c":[1,null,"a b"]}') AS t(c text[])	{1,NULL,"a b"}
SELECT * FROM json_to_record('{"c":[[1,[2]],[3,4]]}') AS t(c int[])	ERROR: 22P02: invalid input syntax for type integer: "[2]"
SELECT coalesce(c::text, 'null') FROM json_to_recordset('[{"c":[1,2]},{"c":"{3}"},{"c":null}]') AS t(c int[])	{1,2}\n{3}\nnull
"#;

#[test]
fn an_array_filled_from_json_is_filled_as_postgresql_fills_it() {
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
    // the hint names the key, and the element, that is no array
    for (sql, want) in [
        (
            r#"SELECT * FROM json_to_record('{"c":[[[1]],[2]]}') AS t(c int[])"#,
            r#"See the array element [1][0] of key "c"."#,
        ),
        (
            r#"SELECT jsonb_populate_record(null::pq4, '{"a":5}')"#,
            r#"See the value of key "a"."#,
        ),
    ] {
        let err = e.execute(sql).unwrap_err();
        let (_, msg) = spg_engine::sqlstate::error_to_wire(&err);
        let (.., hint) = spg_engine::sqlstate::split_detail_and_hint(&msg);
        assert_eq!(hint, Some(want), "{sql}");
    }
}
