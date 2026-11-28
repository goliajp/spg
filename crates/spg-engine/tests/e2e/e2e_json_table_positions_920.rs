//! 9.2.0 — `JSON_TABLE` anywhere in FROM, as PostgreSQL 18.6 takes it:
//! after a comma, in a JOIN with an ON, as a LATERAL item reading the
//! rows before it, with a column alias list, and in a USING or NATURAL
//! join whose columns it supplies. SPG ran it only as the first FROM item:
//! after a comma it answered relation "jt" does not exist, and a USING
//! join refused it as a source without a known schema. A view keeps it and
//! pg_get_viewdef writes it as PostgreSQL does; SPG wrote it back without
//! its closing parenthesis.

use spg_engine::Engine;

use crate::e2e_system_indexes_920::answer;

/// Each statement and PostgreSQL's answer, as in the system index cases.
const CASES: &str = r#"
CREATE TABLE jd1 (id int, j jsonb)	
INSERT INTO jd1 VALUES (1, '{"a":[1,2]}'), (2, '{"a":[3]}'), (3, '{}')	
SELECT jd1.id, jt.v FROM jd1, JSON_TABLE(jd1.j, '$.a[*]' COLUMNS (v int PATH '$')) jt ORDER BY 1, 2	1|1\n1|2\n2|3
CREATE TABLE jd2 (id int, j jsonb)	
INSERT INTO jd2 VALUES (1, '{"a":[1,2]}'), (2, '{"a":[3]}'), (3, '{}')	
SELECT id, v FROM jd2 CROSS JOIN LATERAL JSON_TABLE(j, '$.a[*]' COLUMNS (v int PATH '$')) AS jt ORDER BY 1, 2	1|1\n1|2\n2|3
CREATE TABLE jd3 (id int, j jsonb)	
INSERT INTO jd3 VALUES (1, '{"a":[1,2]}'), (2, '{"a":[3]}'), (3, '{}')	
SELECT id, v FROM jd3 LEFT JOIN JSON_TABLE(jd3.j, '$.a[*]' COLUMNS (v int PATH '$')) jt ON true ORDER BY 1, 2	1|1\n1|2\n2|3\n3|
CREATE TABLE jd4 (id int, j jsonb)	
INSERT INTO jd4 VALUES (1, '{"a":[1,2]}'), (2, '{"a":[3]}')	
SELECT id, v FROM jd4 JOIN JSON_TABLE(jd4.j, '$.a[*]' COLUMNS (v int PATH '$')) jt ON jt.v > 1 ORDER BY 1, 2	1|2\n2|3
SELECT x.n, jt.c FROM (VALUES (1), (2)) x(n), JSON_TABLE('[{"c":10},{"c":20}]'::jsonb, '$[*]' COLUMNS (c int PATH '$.c')) jt ORDER BY 1, 2	1|10\n1|20\n2|10\n2|20
SELECT * FROM JSON_TABLE('[{"c":10},{"c":20}]'::jsonb, '$[*]' COLUMNS (c int PATH '$.c')) jt JOIN (VALUES (20, 'z')) v(c, w) USING (c)	20|z
SELECT * FROM (VALUES (10, 'q')) v(c, w) NATURAL JOIN JSON_TABLE('[{"c":10},{"c":20}]'::jsonb, '$[*]' COLUMNS (c int PATH '$.c')) jt	10|q
SELECT a.c, b.k FROM JSON_TABLE('[{"c":1},{"c":2}]'::jsonb, '$[*]' COLUMNS (c int PATH '$.c')) a, JSON_TABLE('[{"k":"x"}]'::jsonb, '$[*]' COLUMNS (k text PATH '$.k')) b ORDER BY 1	1|x\n2|x
SELECT count(*) FROM (SELECT 1 FROM (VALUES (1)) x, JSON_TABLE('[1,2,3]'::jsonb, '$[*]' COLUMNS (v int PATH '$')) jt WHERE jt.v > 1) s	2
SELECT x.n, jt.* FROM (VALUES (1)) x(n), JSON_TABLE('[{"c":10}]'::jsonb, '$[*]' COLUMNS (o FOR ORDINALITY, c int PATH '$.c')) jt	1|1|10
SELECT jt.w FROM (VALUES ('[5,6]'::jsonb)) x(doc), JSON_TABLE(x.doc, '$[*]' COLUMNS (v int PATH '$')) AS jt(w) ORDER BY 1	5\n6
CREATE TABLE jd5 (id int, j jsonb)	
INSERT INTO jd5 VALUES (1, '{"a":[1,2]}')	
SELECT jd5.id, jt.v, d2.id FROM jd5, JSON_TABLE(jd5.j, '$.a[*]' COLUMNS (v int PATH '$')) jt, jd5 d2 WHERE d2.id = jt.v ORDER BY 2	1|1|1
CREATE TABLE jd6 (id int, j jsonb)	
CREATE VIEW jvx AS SELECT jd6.id, jt.v FROM jd6, JSON_TABLE(jd6.j, '$.a[*]' COLUMNS (v int PATH '$')) jt	
SELECT pg_get_viewdef('jvx'::regclass, true)	 SELECT jd6.id,\n    jt.v\n   FROM jd6,\n    LATERAL JSON_TABLE(\n            jd6.j, '$."a"[*]' AS json_table_path_0\n            COLUMNS (\n                v integer PATH '$'\n            )\n        ) jt;
CREATE TABLE jd7 (id int, j jsonb)	
CREATE VIEW jvy AS SELECT jd7.id, jt.v FROM jd7 LEFT JOIN JSON_TABLE(j, '$.a[*]' COLUMNS (v int PATH '$', x text PATH '$.x' DEFAULT 'd' ON EMPTY ERROR ON ERROR, o FOR ORDINALITY, NESTED PATH '$.n[*]' COLUMNS (n int PATH '$'))) jt ON true	
SELECT pg_get_viewdef('jvy'::regclass, true)	 SELECT jd7.id,\n    jt.v\n   FROM jd7\n     LEFT JOIN LATERAL JSON_TABLE(\n            jd7.j, '$."a"[*]' AS json_table_path_0\n            COLUMNS (\n                v integer PATH '$',\n                x text PATH '$."x"' DEFAULT 'd'::text ON EMPTY ERROR ON ERROR,\n                o FOR ORDINALITY,\n                NESTED PATH '$."n"[*]' AS json_table_path_1\n                COLUMNS (\n                    n integer PATH '$'\n                )\n            )\n        ) jt ON true;
CREATE VIEW jvz AS SELECT * FROM JSON_TABLE('[1]'::jsonb, '$[*]' PASSING 3 AS m COLUMNS (v int PATH '$ ? (@ < $m)', j jsonb PATH '$', f text FORMAT JSON PATH '$' WITH WRAPPER, e bool EXISTS PATH '$')) t	
SELECT pg_get_viewdef('jvz'::regclass, true)	 SELECT v,\n    j,\n    f,\n    e\n   FROM JSON_TABLE(\n            '[1]'::jsonb, '$[*]' AS json_table_path_0\n            PASSING\n                3 AS m\n            COLUMNS (\n                v integer PATH '$?(@ < $"m")',\n                j jsonb PATH '$' WITHOUT WRAPPER KEEP QUOTES,\n                f text FORMAT JSON PATH '$' WITH UNCONDITIONAL WRAPPER KEEP QUOTES,\n                e boolean EXISTS PATH '$'\n            )\n        ) t;
"#;

#[test]
fn json_table_stands_anywhere_in_from() {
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
