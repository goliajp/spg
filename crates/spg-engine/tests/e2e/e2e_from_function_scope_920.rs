//! 9.2.0 — a subquery whose FROM is a built-in table function reads the
//! outer row: the function's columns are known (`json_each_text` gives
//! `key` and `value`), so a bare name it does not supply, the outer
//! relation's whole row included, is the outer one, and a name it does
//! supply is its own. SPG gave up on any such FROM, so
//! `(SELECT count(*) FROM json_each_text(row_to_json(a))) FROM t a` failed
//! with column "a" does not exist, and a cast to a table's row type in
//! `json_each_text`'s or `JSON_TABLE`'s argument, or to an enum in a
//! `JSON_TABLE` default, found no such type. And `ALTER COLUMN … SET STATISTICS`
//! reaches the inheritance children unless `ONLY` is written; SPG changed
//! the named table alone. The answers are PostgreSQL 18.6's.

use spg_engine::Engine;

use crate::e2e_system_indexes_920::answer;

/// Each statement and PostgreSQL's answer, as in the system index cases.
const CASES: &str = r#"
CREATE TABLE q1 (x int, key text)	
INSERT INTO q1 VALUES (1, 'outer'), (2, NULL)	
SELECT x, (SELECT count(*) FROM json_each_text(row_to_json(a))) FROM q1 a ORDER BY x	1|2\n2|2
CREATE TABLE q2 (x int, key text)	
INSERT INTO q2 VALUES (1, 'outer')	
SELECT (SELECT string_agg(key || '=' || coalesce(value, '-'), ',' ORDER BY key) FROM jsonb_each_text(to_jsonb(a))) FROM q2 a	key=outer,x=1
CREATE TABLE q3 (x int, key text)	
INSERT INTO q3 VALUES (1, 'outer')	
SELECT (SELECT count(*) FROM jsonb_each(to_jsonb(a)) WHERE key = 'x') FROM q3 a	1
CREATE TABLE q4 (x int, key text)	
INSERT INTO q4 VALUES (1, 'outer')	
SELECT (SELECT max(ordinality) FROM jsonb_array_elements(to_jsonb(ARRAY[a.x, a.x])) WITH ORDINALITY) FROM q4 a	2
CREATE TABLE q5 (x int, key text)	
INSERT INTO q5 VALUES (1, 'outer')	
SELECT (SELECT string_agg(e::text, ',') FROM jsonb_array_elements(to_jsonb(ARRAY[x, x + 1])) e) FROM q5 a	1,2
CREATE TABLE q6 (x int, key text)	
INSERT INTO q6 VALUES (3, 'k')	
SELECT (SELECT k FROM json_each_text(row_to_json(a)) AS t(k, v) WHERE v = '3') FROM q6 a	x
CREATE TABLE z1 (a int, b int)	
CREATE TABLE z2 () INHERITS (z1)	
ALTER TABLE z1 ALTER a SET STATISTICS 50	
ALTER TABLE ONLY z1 ALTER b SET STATISTICS 70	
SELECT attrelid::regclass, attname, attstattarget FROM pg_attribute WHERE attrelid IN ('z1'::regclass, 'z2'::regclass) AND attnum > 0 ORDER BY 1, attnum	z1|a|50\nz1|b|70\nz2|a|50\nz2|b|
CREATE TABLE q7 (x int, key text)	
SELECT * FROM json_each_text(row_to_json(ROW(1, 'a')::q7)) ORDER BY key	key|a\nx|1
CREATE TABLE q8 (x int, key text)	
SELECT * FROM JSON_TABLE(to_jsonb(ROW(1, 'a')::q8), '$' COLUMNS (x int PATH '$.x', k text PATH '$.key'))	1|a
CREATE TYPE color AS ENUM ('red', 'blue')	
SELECT * FROM JSON_TABLE('{"a":5}'::jsonb, '$' COLUMNS (c color PATH '$.zz' DEFAULT 'red'::color ON EMPTY))	red
"#;

#[test]
fn a_subquery_over_a_table_function_reads_the_outer_row() {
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
