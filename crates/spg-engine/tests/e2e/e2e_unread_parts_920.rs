//! 9.2.0 — what PostgreSQL 18.6 never computes, because nothing reads
//! it, fails no statement: an EXISTS subquery's select list, ORDER BY,
//! DISTINCT and GROUP BY keys (unless an aggregate, HAVING, a set
//! operation, OFFSET or a LIMIT other than a positive constant makes them
//! matter); a WITH query nothing reads; a FROM subquery's output nothing
//! outside it reads. And a call of a function that does not exist is
//! refused before its arguments are computed. SPG computed each and
//! failed with `division by zero`. Expected values are PostgreSQL 18.6's.
//!
//! Still computed, as PostgreSQL does not: a WITH query an EXISTS reads
//! (PostgreSQL inlines it, then drops the select list), and a FROM
//! subquery's unread output that calls a function.

use crate::e2e_fk_internal_triggers_920::run;
use spg_engine::Engine;

#[test]
fn what_nothing_reads_is_not_computed() {
    let mut e = Engine::new();
    for (sql, want) in [
        (r#"CREATE TABLE mt (a int)"#, r#""#),
        (r#"INSERT INTO mt VALUES (1), (2)"#, r#""#),
        (
            r#"SELECT exists (SELECT 1/0 FROM mt), exists (SELECT 1/0), NOT exists (SELECT 1/0 FROM mt WHERE false)"#,
            r#"t|t|t"#,
        ),
        (
            r#"SELECT count(*) FROM mt WHERE exists (SELECT 1/0 FROM mt m2 WHERE m2.a = mt.a)"#,
            r#"2"#,
        ),
        (
            r#"SELECT exists (SELECT 1/0 FROM mt GROUP BY a), exists (SELECT DISTINCT 1/0 FROM mt), exists (SELECT a FROM mt ORDER BY 1/0), exists (SELECT 1/0 FROM mt LIMIT 1), exists (SELECT 1 FROM mt GROUP BY 1/0)"#,
            r#"t|t|t|t|t"#,
        ),
        (
            r#"SELECT exists (SELECT count(*), 1/0 FROM mt)"#,
            r#"ERROR:  22012: division by zero"#,
        ),
        (
            r#"SELECT exists (SELECT 1/0 FROM mt GROUP BY a HAVING true)"#,
            r#"ERROR:  22012: division by zero"#,
        ),
        (
            r#"SELECT exists (SELECT 1/0 FROM mt LIMIT 0)"#,
            r#"ERROR:  22012: division by zero"#,
        ),
        (
            r#"SELECT exists (SELECT 1/0 FROM mt OFFSET 1)"#,
            r#"ERROR:  22012: division by zero"#,
        ),
        (
            r#"SELECT exists (SELECT 1/0 FROM mt UNION SELECT 1)"#,
            r#"ERROR:  22012: division by zero"#,
        ),
        (r#"WITH c AS (SELECT 1/0) SELECT 1"#, r#"1"#),
        (
            r#"WITH c AS (SELECT 1/0 AS x), d AS (SELECT * FROM c) SELECT 1"#,
            r#"1"#,
        ),
        (
            r#"WITH c AS (SELECT 1/0 AS x), d AS (SELECT * FROM c) SELECT * FROM d"#,
            r#"ERROR:  22012: division by zero"#,
        ),
        (
            r#"WITH c AS (SELECT a FROM mt), d AS (SELECT 1/0) SELECT count(*) FROM c"#,
            r#"2"#,
        ),
        (
            r#"WITH RECURSIVE r(n) AS (SELECT 1 UNION ALL SELECT n + 1 FROM r WHERE n < 3), z AS (SELECT 1/0) SELECT count(*) FROM r"#,
            r#"3"#,
        ),
        (r#"SELECT (WITH c AS (SELECT 1/0) SELECT 5)"#, r#"5"#),
        // a recursive one reading itself is still read by nothing
        (
            r#"WITH RECURSIVE r(n) AS (SELECT 1/0 UNION ALL SELECT n + 1 FROM r WHERE n < 3) SELECT 1"#,
            r#"1"#,
        ),
        (
            r#"WITH w AS (INSERT INTO mt VALUES (9) RETURNING a), c AS (SELECT 1/0) SELECT 1"#,
            r#"1"#,
        ),
        (r#"SELECT count(*) FROM mt"#, r#"3"#),
        (r#"DELETE FROM mt WHERE a = 9"#, r#""#),
        (
            r#"SELECT count(*) FROM mt, LATERAL (SELECT 1/0 AS y) l"#,
            r#"2"#,
        ),
        (
            r#"SELECT count(*) FROM mt, LATERAL (SELECT 1/0 AS y) l WHERE false"#,
            r#"0"#,
        ),
        (
            r#"SELECT count(*) FROM mt, (SELECT 1/0 AS y, 5 z) l WHERE z = 5"#,
            r#"2"#,
        ),
        (
            r#"SELECT l.z FROM mt, LATERAL (SELECT mt.a / 0 AS y, mt.a z) l ORDER BY 1"#,
            r#"1
2"#,
        ),
        (
            r#"SELECT count(*) FROM mt, LATERAL (SELECT 1/0 AS y) l WHERE y IS NULL"#,
            r#"ERROR:  22012: division by zero"#,
        ),
        (
            r#"SELECT count(*) FROM mt, LATERAL (SELECT 1/0 AS y) l WHERE l IS NOT NULL"#,
            r#"ERROR:  22012: division by zero"#,
        ),
        (
            r#"SELECT count(*) FROM (SELECT a, a/0 b FROM mt) s"#,
            r#"2"#,
        ),
        // what is not computed is still analysed: a missing name is refused
        (
            r#"SELECT exists (SELECT nosuch FROM mt)"#,
            r#"ERROR:  42703: column "nosuch" does not exist"#,
        ),
        (
            r#"WITH c AS (SELECT nosuch FROM mt) SELECT 1"#,
            r#"ERROR:  42703: column "nosuch" does not exist"#,
        ),
        (
            r#"WITH c AS (SELECT a FROM mt WHERE nosuch > 0) SELECT 1"#,
            r#"ERROR:  42703: column "nosuch" does not exist"#,
        ),
        (
            r#"WITH c AS (SELECT * FROM nosuchtable) SELECT 1"#,
            r#"ERROR:  42P01: relation "nosuchtable" does not exist"#,
        ),
        // and an unread FROM subquery output naming what no FROM item in reach has
        (
            r#"SELECT count(*) FROM (SELECT a, nosuch b FROM mt) s"#,
            r#"ERROR:  42703: column "nosuch" does not exist"#,
        ),
        (
            r#"SELECT a FROM (SELECT a, mt.nosuch b FROM mt) s"#,
            r#"ERROR:  42703: column mt.nosuch does not exist"#,
        ),
        (
            r#"SELECT count(*) FROM mt m, LATERAL (SELECT m.nosuch FROM mt) z"#,
            r#"ERROR:  42703: column m.nosuch does not exist"#,
        ),
        (
            r#"WITH c AS (SELECT 1 x) SELECT count(*) FROM (SELECT y FROM c) s"#,
            r#"ERROR:  42703: column "y" does not exist"#,
        ),
        (
            r#"SELECT count(*) FROM (SELECT a, current_user u, session_user s, user x, current_schema c, current_role r, current_catalog k FROM mt) s"#,
            r#"2"#,
        ),
        (
            r#"SELECT count(*) FROM (SELECT ctid, tableoid, xmin, a FROM mt) s"#,
            r#"2"#,
        ),
        // an output with no name of its own is `?column?`, which reads it
        (
            r#"SELECT count(*) FROM generate_series(1, 3) g, LATERAL (SELECT 1/0) z WHERE false"#,
            r#"0"#,
        ),
        (
            r#"SELECT count(*) FROM generate_series(1, 3) g, LATERAL (SELECT 1/0) z"#,
            r#"3"#,
        ),
        (
            r#"SELECT "?column?", int4 FROM generate_series(1, 2) g, LATERAL (SELECT -5, (5)::int) z"#,
            "-5|5\n-5|5",
        ),
        (
            r#"SELECT count(*) FROM mt m, LATERAL (SELECT m.a, a q FROM mt) z"#,
            r#"4"#,
        ),
        (
            r#"WITH c AS (SELECT 1 x) SELECT count(*) FROM (SELECT x, mt FROM c, mt) s"#,
            r#"2"#,
        ),
        (r#"SELECT exists (SELECT 1/0, a FROM mt)"#, r#"t"#),
        (r#"WITH c AS (SELECT a/0 FROM mt) SELECT 1"#, r#"1"#),
        // a volatile call stays, as does an output a DISTINCT or GROUP BY
        // of its own subquery reads; UNION ALL's branches each drop it
        (r#"CREATE SEQUENCE sq"#, r#""#),
        (
            r#"SELECT count(*) FROM mt, LATERAL (SELECT nextval('sq') AS y) l"#,
            r#"2"#,
        ),
        (r#"SELECT currval('sq')"#, r#"1"#),
        (
            r#"SELECT count(*) FROM (SELECT DISTINCT a, a/0 b FROM mt) s"#,
            r#"ERROR:  22012: division by zero"#,
        ),
        (
            r#"SELECT count(*) FROM (SELECT a, a/0 b FROM mt GROUP BY a, b) s"#,
            r#"ERROR:  22012: division by zero"#,
        ),
        (
            r#"SELECT count(*) FROM (SELECT a, a/0 b FROM mt UNION ALL SELECT 1, 2) s"#,
            r#"3"#,
        ),
        // a join's USING list reads its columns, a NATURAL join every shared
        // one, and `s (x)` names an output anew
        (
            r#"SELECT count(*) FROM (SELECT a, a/0 b FROM mt) s JOIN (SELECT 1 b) z USING (b)"#,
            r#"ERROR:  22012: division by zero"#,
        ),
        (
            r#"SELECT count(*) FROM (SELECT a, a/0 b FROM mt) s NATURAL JOIN (SELECT 1 b) z"#,
            r#"ERROR:  22012: division by zero"#,
        ),
        (
            r#"SELECT count(*) FROM (VALUES (1, 2)) v(p, q) WHERE q = 2"#,
            r#"1"#,
        ),
        // another FROM item's subquery reading an output reads it
        (
            r#"SELECT z.y2 FROM (SELECT a/0 y FROM mt) s, LATERAL (SELECT s.y y2) z"#,
            r#"ERROR:  22012: division by zero"#,
        ),
        (
            r#"SELECT count(*) FROM (SELECT a, a/0 b FROM mt UNION SELECT 1, 2) s"#,
            r#"ERROR:  22012: division by zero"#,
        ),
        (
            r#"SELECT nosuchfn(1/0)"#,
            r#"ERROR:  42883: function nosuchfn(integer) does not exist
HINT:  No function matches the given name and argument types. You might need to add explicit type casts."#,
        ),
        (
            r#"SELECT nosuchfn(a/0) FROM mt"#,
            r#"ERROR:  42883: function nosuchfn(integer) does not exist
HINT:  No function matches the given name and argument types. You might need to add explicit type casts."#,
        ),
    ] {
        assert_eq!(run(&mut e, sql), want, "{sql}");
    }
}
