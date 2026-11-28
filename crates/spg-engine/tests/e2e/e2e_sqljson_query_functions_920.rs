//! 9.2.0 — `JSON_EXISTS`, `JSON_VALUE` and `JSON_QUERY` in their own
//! syntax, as PostgreSQL 18.6 runs them: PASSING variables, RETURNING a
//! type read by its input function, the JSON_QUERY wrapper and quotes,
//! and each ON EMPTY / ON ERROR behavior, with PostgreSQL's refusals of a
//! behavior a function does not take and of a DEFAULT that is not a
//! constant, function or operator. SPG had only a two-argument
//! `JSON_VALUE`, which returned an array or object where PostgreSQL
//! returns NULL, and neither of the other two.

use spg_engine::Engine;

use crate::e2e_system_indexes_920::answer;

/// Each statement and PostgreSQL's answer, as in the system index cases.
const CASES: &str = r#"
SELECT JSON_EXISTS(jsonb '{"a":1}', '$.a'), JSON_EXISTS(jsonb '{"a":1}', '$.b'), JSON_EXISTS(jsonb '{"a":1}', 'strict $.b'), JSON_EXISTS(jsonb '[1,2]', '$[5]')	t|f|f|f
SELECT JSON_EXISTS(jsonb '{"a":1}', 'strict $.b' ERROR ON ERROR)	ERROR: 2203A: JSON object does not contain key "b"
SELECT JSON_EXISTS(jsonb '{"a":1}', 'strict $.b' TRUE ON ERROR), JSON_EXISTS(jsonb '{"a":1}', 'strict $.b' FALSE ON ERROR), JSON_EXISTS(jsonb '{"a":1}', 'strict $.b' UNKNOWN ON ERROR) IS NULL	t|f|t
SELECT JSON_EXISTS(jsonb '{"a":3}', '$.a ? (@ > $x)' PASSING 2 AS x), JSON_EXISTS(jsonb '{"a":3}', '$.a ? (@ > $x)' PASSING 5 AS x)	t|f
SELECT JSON_EXISTS(jsonb '{"a":1}', '$.a' RETURNING int)	ERROR: 42601: syntax error at or near "RETURNING"
SELECT JSON_EXISTS('{"a":1}', '$.a'), JSON_EXISTS('{"a":1}'::json, '$.a'), JSON_EXISTS(NULL::jsonb, '$.a') IS NULL	t|t|t
SELECT JSON_VALUE(jsonb '{"a":1}', '$.a'), pg_typeof(JSON_VALUE(jsonb '{"a":1}', '$.a'))	1|text
SELECT JSON_VALUE(jsonb '{"a":1}', '$.a' RETURNING int) + 1, pg_typeof(JSON_VALUE(jsonb '{"a":1}', '$.a' RETURNING int))	2|integer
SELECT JSON_VALUE(jsonb '{"a":"x"}', '$.a' RETURNING int)	
SELECT JSON_VALUE(jsonb '{"a":"x"}', '$.a' RETURNING int ERROR ON ERROR)	ERROR: 22P02: invalid input syntax for type integer: "x"
SELECT JSON_VALUE(jsonb '{"a":"x"}', '$.a' RETURNING int DEFAULT 7 ON ERROR)	7
SELECT JSON_VALUE(jsonb '{}', '$.a' DEFAULT 'd' ON EMPTY), JSON_VALUE(jsonb '{}', '$.a' RETURNING int DEFAULT 5 ON EMPTY)	d|5
SELECT JSON_VALUE(jsonb '{}', '$.a' ERROR ON EMPTY)	ERROR: 22035: no SQL/JSON item found for specified path
SELECT JSON_VALUE(jsonb '{}', 'strict $.a')	
SELECT JSON_VALUE(jsonb '{}', 'strict $.a' ERROR ON ERROR)	ERROR: 2203A: JSON object does not contain key "a"
SELECT JSON_VALUE(jsonb '{}', 'strict $.a' ERROR ON EMPTY)	
SELECT JSON_VALUE(jsonb '{}', 'strict $.a' DEFAULT 'e' ON ERROR), JSON_VALUE(jsonb '{}', 'strict $.a' DEFAULT 'm' ON EMPTY DEFAULT 'e' ON ERROR)	e|e
SELECT JSON_VALUE(jsonb '{"a":[1,2]}', '$.a') IS NULL, JSON_VALUE(jsonb '{"a":{"b":1}}', '$.a') IS NULL	t|t
SELECT JSON_VALUE(jsonb '{"a":[1,2]}', '$.a' ERROR ON ERROR)	ERROR: 2203F: JSON path expression in JSON_VALUE must return single scalar item
SELECT JSON_VALUE(jsonb '{"a":[1,2]}', '$.a[*]' ERROR ON ERROR)	ERROR: 22034: JSON path expression in JSON_VALUE must return single scalar item
SELECT JSON_VALUE(jsonb '{"a":[1,2]}', '$.a[*]'), JSON_VALUE(jsonb '{"a":[5]}', '$.a[*]')	|5
SELECT JSON_VALUE(jsonb '{"a":null}', '$.a') IS NULL, JSON_VALUE(jsonb '{"a":null}', '$.a' RETURNING int) IS NULL	t|t
SELECT JSON_VALUE(jsonb '{"a":true}', '$.a'), JSON_VALUE(jsonb '{"a":true}', '$.a' RETURNING bool), JSON_VALUE(jsonb '{"a":1.50}', '$.a'), JSON_VALUE(jsonb '{"a":1.50}', '$.a' RETURNING numeric(5,1))	t|t|1.50|1.5
SELECT JSON_VALUE(jsonb '{"a":"2024-01-02"}', '$.a' RETURNING date), JSON_VALUE(jsonb '{"a":"abc"}', '$.a' RETURNING varchar(2)), JSON_VALUE(jsonb '{"a":"abc"}', '$.a' RETURNING char(5)) || '|'	2024-01-02||abc|
SELECT JSON_VALUE(jsonb '{"a":"abc"}', '$.a' RETURNING varchar(2) ERROR ON ERROR)	ERROR: 22001: value too long for type character varying(2)
SELECT JSON_VALUE(jsonb '{"a":1}', '$.a' RETURNING jsonb), JSON_VALUE(jsonb '{"a":"x"}', '$.a' RETURNING json)	1|"x"
SELECT JSON_VALUE(jsonb '{"a":1}', '$.b' PASSING 1 AS x DEFAULT 'q' ON EMPTY), JSON_VALUE(jsonb '{"a":1}', '$x' PASSING 'v' AS x), JSON_VALUE(jsonb '{"a":1}', '$x + $y' PASSING 2 AS x, 3 AS y)	q|v|5
SELECT JSON_VALUE('{"a":1}', '$.a'), JSON_VALUE('{"a":1}'::json, '$.a'), JSON_VALUE(NULL::jsonb, '$.a') IS NULL, JSON_VALUE(jsonb '{"a":1}', NULL) IS NULL	1|1|t|t
SELECT JSON_VALUE(jsonb '{"a":"x"}', '$.a' RETURNING int DEFAULT 'zz' ON ERROR)	ERROR: 22P02: invalid input syntax for type integer: "zz"
SELECT JSON_VALUE(jsonb '{}', '$.a' RETURNING int DEFAULT 'zz' ON EMPTY)	ERROR: 22P02: invalid input syntax for type integer: "zz"
SELECT JSON_VALUE(jsonb '[1,2]', 'lax $[*] ? (@ > 1)'), JSON_VALUE(jsonb '{"a":{"b":7}}', '$.a.b'), JSON_VALUE(jsonb '{"a":"é"}', '$.a')	2|7|é
SELECT JSON_VALUE(jsonb '{"a":1}', '$.a' NULL ON EMPTY NULL ON ERROR)	1
SELECT JSON_VALUE(jsonb '{"a":1}', '$.a' EMPTY ON ERROR)	ERROR: 42601: invalid ON ERROR behavior\nDETAIL: Only ERROR, NULL, or DEFAULT expression is allowed in ON ERROR for JSON_VALUE().
SELECT JSON_QUERY(jsonb '{"a":[1,2]}', '$.a'), pg_typeof(JSON_QUERY(jsonb '{"a":[1,2]}', '$.a'))	[1, 2]|jsonb
SELECT JSON_QUERY(jsonb '{"a":[1,2]}', '$.a[*]') IS NULL, JSON_QUERY(jsonb '{"a":[1,2]}', '$.a[*]' WITH WRAPPER), JSON_QUERY(jsonb '{"a":[1,2]}', '$.a[*]' WITH CONDITIONAL WRAPPER), JSON_QUERY(jsonb '{"a":[1,2]}', '$.a[*]' WITH UNCONDITIONAL ARRAY WRAPPER)	t|[1, 2]|[1, 2]|[1, 2]
SELECT JSON_QUERY(jsonb '{"a":[1,2]}', '$.a[*]' ERROR ON ERROR)	ERROR: 22034: JSON path expression in JSON_QUERY must return single item when no wrapper is requested
SELECT JSON_QUERY(jsonb '{"a":[1,2]}', '$.a' WITH WRAPPER), JSON_QUERY(jsonb '{"a":[1,2]}', '$.a' WITH CONDITIONAL WRAPPER), JSON_QUERY(jsonb '{"a":1}', '$.a' WITH CONDITIONAL WRAPPER), JSON_QUERY(jsonb '{"a":1}', '$.a' WITHOUT WRAPPER), JSON_QUERY(jsonb '{"a":1}', '$.a' WITHOUT ARRAY WRAPPER)	[[1, 2]]|[1, 2]|1|1|1
SELECT JSON_QUERY(jsonb '{"a":"x"}', '$.a'), JSON_QUERY(jsonb '{"a":"x"}', '$.a' KEEP QUOTES), JSON_QUERY(jsonb '{"a":"x"}', '$.a' OMIT QUOTES), JSON_QUERY(jsonb '{"a":"x"}', '$.a' OMIT QUOTES ON SCALAR STRING), JSON_QUERY(jsonb '{"a":"x"}', '$.a' RETURNING text OMIT QUOTES)	"x"|"x"|||x
SELECT JSON_QUERY(jsonb '{"a":"x"}', '$.a' WITH WRAPPER OMIT QUOTES)	ERROR: 42601: SQL/JSON QUOTES behavior must not be specified when WITH WRAPPER is used
SELECT JSON_QUERY(jsonb '{"a":"[1]"}', '$.a' OMIT QUOTES), JSON_QUERY(jsonb '{"a":"x y"}', '$.a' OMIT QUOTES) IS NULL	[1]|t
SELECT JSON_QUERY(jsonb '{"a":"x y"}', '$.a' OMIT QUOTES ERROR ON ERROR)	ERROR: 22P02: invalid input syntax for type json\nDETAIL: Token "x" is invalid.
SELECT JSON_QUERY(jsonb '{}', '$.a') IS NULL, JSON_QUERY(jsonb '{}', '$.a' EMPTY ON EMPTY), JSON_QUERY(jsonb '{}', '$.a' EMPTY ARRAY ON EMPTY), JSON_QUERY(jsonb '{}', '$.a' EMPTY OBJECT ON EMPTY), JSON_QUERY(jsonb '{}', '$.a' DEFAULT '[9]' ON EMPTY)	t|[]|[]|{}|[9]
SELECT JSON_QUERY(jsonb '{}', '$.a' ERROR ON EMPTY)	ERROR: 22035: no SQL/JSON item found for specified path
SELECT JSON_QUERY(jsonb '{}', 'strict $.a' EMPTY ARRAY ON ERROR), JSON_QUERY(jsonb '{}', 'strict $.a' EMPTY OBJECT ON ERROR), JSON_QUERY(jsonb '{}', 'strict $.a' DEFAULT '"d"' ON ERROR)	[]|{}|"d"
SELECT JSON_QUERY(jsonb '{"a":[1,2]}', '$.a' RETURNING text), JSON_QUERY(jsonb '{"a":[1,2]}', '$.a' RETURNING json), JSON_QUERY(jsonb '{"a":[1,2]}', '$.a' RETURNING int[])	[1, 2]|[1, 2]|{1,2}
SELECT JSON_QUERY(jsonb '{"a":[1,2]}', '$.a' RETURNING text FORMAT JSON), JSON_QUERY(jsonb '{"a":[1, 2]}', '$.a' RETURNING bytea)	[1, 2]|\x5b312c20325d
SELECT JSON_QUERY(jsonb '{"a":1}', '$.a' RETURNING int), JSON_QUERY(jsonb '{"a":"x"}', '$.a' RETURNING int)	1|
SELECT JSON_QUERY(jsonb '{"a":"x"}', '$.a' RETURNING int ERROR ON ERROR)	ERROR: 22P02: invalid input syntax for type integer: ""x""
SELECT JSON_QUERY('{"a":[1,2]}', '$.a'), JSON_QUERY('{"a":[1,2]}'::json, '$.a'), JSON_QUERY(jsonb '{"a":[3]}', '$.a[$i]' PASSING 0 AS i)	[1, 2]|[1, 2]|3
SELECT JSON_QUERY(jsonb '{"a":1}', '$.a' WITH WRAPPER KEEP QUOTES), JSON_QUERY(jsonb '{"a":[]}', '$.a[*]' WITH CONDITIONAL WRAPPER) IS NULL, JSON_QUERY(jsonb '{"a":[]}', '$.a[*]' WITH WRAPPER)	[1]|t|
SELECT JSON_QUERY(jsonb '{"a":[]}', '$.a[*]' WITH WRAPPER EMPTY ON EMPTY)	[]
SELECT JSON_VALUE(jsonb '{"a":1}', 'strict $.a.b'), JSON_QUERY(jsonb '{"a":1}', 'strict $.a.b') IS NULL, JSON_EXISTS(jsonb '{"a":1}', 'strict $.a.b')	|t|f
SELECT JSON_VALUE(jsonb '{"a":1}', '$.a ? (@ == "x")') IS NULL, JSON_VALUE(jsonb '1', '$'), JSON_VALUE(jsonb '"s"', '$'), JSON_VALUE(jsonb 'null', '$') IS NULL	t|1|s|t
SELECT JSON_VALUE(jsonb '{"a":1}', '$.a' RETURNING text DEFAULT 1 + 1 ON EMPTY)	1
SELECT x, JSON_VALUE(jsonb '{"a":1}', '$.b' DEFAULT x ON EMPTY) FROM (SELECT 'q' AS x) s	ERROR: 42804: can only specify a constant, non-aggregate function, or operator expression for DEFAULT
SELECT x, JSON_VALUE(jsonb '{"a":1}', '$.b' DEFAULT x || 'z' ON EMPTY) FROM (SELECT 'q' AS x) s	ERROR: 42804: DEFAULT expression must not contain column references
SELECT JSON_VALUE(jsonb '{"a":1}', '$.b' DEFAULT coalesce('a', 'b') ON EMPTY)	ERROR: 42804: can only specify a constant, non-aggregate function, or operator expression for DEFAULT
SELECT JSON_VALUE(jsonb '{"a":1}', '$.b' DEFAULT generate_series(1, 2) ON EMPTY)	ERROR: 42804: DEFAULT expression must not return a set
SELECT JSON_VALUE(jsonb '{"a":1}', '$.b' DEFAULT count(*) ON EMPTY)	ERROR: 42804: can only specify a constant, non-aggregate function, or operator expression for DEFAULT
SELECT JSON_VALUE(jsonb '{"a":1}', '$.b' DEFAULT (SELECT 'k') ON EMPTY)	ERROR: 42804: can only specify a constant, non-aggregate function, or operator expression for DEFAULT
SELECT JSON_VALUE(jsonb '{"a":1}', '$.b' DEFAULT 'k'::text ON EMPTY), JSON_VALUE(jsonb '{"a":1}', '$.b' DEFAULT upper('k') ON EMPTY)	k|K
SELECT JSON_VALUE(jsonb '{"a":1}', '$.a' RETURNING int DEFAULT 'zz' ON EMPTY)	ERROR: 22P02: invalid input syntax for type integer: "zz"
SELECT JSON_VALUE(jsonb '{"a":[1,2]}', '$.a' DEFAULT 'zz' ON ERROR), JSON_QUERY(jsonb '{"a":"x"}', '$.a' RETURNING int DEFAULT 4 ON ERROR)	zz|4
SELECT JSON_VALUE(jsonb '{"a":1}', '$a')	ERROR: 42704: could not find jsonpath variable "a"
SELECT JSON_VALUE(jsonb '{"a":1}', '$.a' PASSING 1 AS x, 2 AS x)	1
SELECT JSON_VALUE(jsonb '{"a":1}', 'lax $.a' RETURNING int EMPTY ARRAY ON EMPTY)	ERROR: 42601: invalid ON EMPTY behavior\nDETAIL: Only ERROR, NULL, or DEFAULT expression is allowed in ON EMPTY for JSON_VALUE().
SELECT JSON_EXISTS(jsonb '{"a":1}', '$.a' NULL ON ERROR)	ERROR: 42601: invalid ON ERROR behavior\nDETAIL: Only ERROR, TRUE, FALSE, or UNKNOWN is allowed in ON ERROR for JSON_EXISTS().
SELECT JSON_VALUE(jsonb '{"a":"1"}', '$.a' RETURNING int), JSON_VALUE(jsonb '{"a":1.7}', '$.a' RETURNING int) IS NULL, JSON_VALUE(jsonb '{"a":"t"}', '$.a' RETURNING bool)	1|t|t
SELECT JSON_VALUE(jsonb '{"a":1.7}', '$.a' RETURNING int ERROR ON ERROR)	ERROR: 22P02: invalid input syntax for type integer: "1.7"
SELECT JSON_VALUE(jsonb '{"a":"2024-01-02 03:04:05+00"}', '$.a' RETURNING timestamptz) IS NOT NULL, JSON_VALUE(jsonb '{"a":[1]}', '$.a[0]' RETURNING int4)	t|1
CREATE VIEW sjv AS SELECT JSON_VALUE(jsonb '{"a":1}', '$.a' RETURNING int DEFAULT 3 ON EMPTY ERROR ON ERROR) AS v, JSON_QUERY(jsonb '{"a":[1]}', '$.a[*]' WITH CONDITIONAL WRAPPER EMPTY OBJECT ON EMPTY) AS q, JSON_QUERY(jsonb '{"a":"s"}', '$.a' RETURNING text OMIT QUOTES) AS o, JSON_EXISTS(jsonb '{}', '$.x' PASSING 1 AS y TRUE ON ERROR) AS e	
SELECT pg_get_viewdef('sjv'::regclass, true)	 SELECT JSON_VALUE('{"a": 1}'::jsonb, '$."a"' RETURNING integer DEFAULT 3 ON EMPTY ERROR ON ERROR) AS v,\n    JSON_QUERY('{"a": [1]}'::jsonb, '$."a"[*]' RETURNING jsonb WITH CONDITIONAL WRAPPER KEEP QUOTES EMPTY OBJECT ON EMPTY) AS q,\n    JSON_QUERY('{"a": "s"}'::jsonb, '$."a"' RETURNING text WITHOUT WRAPPER OMIT QUOTES) AS o,\n    JSON_EXISTS('{}'::jsonb, '$."x"' PASSING 1 AS y TRUE ON ERROR) AS e;
SELECT * FROM sjv	1|1|s|f
SELECT pg_typeof(JSON_EXISTS(jsonb '{}', '$.a')), pg_typeof(JSON_VALUE(jsonb '{}', '$.a' RETURNING date))	boolean|date
"#;

#[test]
fn the_sqljson_query_functions_answer_as_postgresql_does() {
    let mut e = Engine::new();
    let mut wrong = Vec::new();
    for line in CASES.lines().filter(|l| !l.is_empty()) {
        let (sql, want) = line.split_once('\t').unwrap();
        let got = answer(&mut e, sql);
        if got != want {
            wrong.push(format!("{sql}\n  want {want}\n  got  {got}"));
        }
    }
    assert!(
        wrong.is_empty(),
        "{} wrong\n{}",
        wrong.len(),
        wrong.join("\n")
    );
    let err = e
        .execute(r#"SELECT JSON_QUERY(jsonb '[1,2]', '$[*]' ERROR ON ERROR)"#)
        .unwrap_err();
    let (_, msg) = spg_engine::sqlstate::error_to_wire(&err);
    let (.., hint) = spg_engine::sqlstate::split_detail_and_hint(&msg);
    assert_eq!(
        hint,
        Some("Use the WITH WRAPPER clause to wrap SQL/JSON items into an array.")
    );
}
