//! 9.2.0 — a rule's UPDATE or DELETE whose FROM or USING list reads NEW or
//! OLD runs as on PostgreSQL 18.6 whatever shape that list has: a subquery
//! after JOIN, LEFT JOIN or CROSS JOIN, after a comma, inside a
//! parenthesized join or a parenthesized set operation, a USING list
//! holding a join's own `USING (id)`, and an `IS [NOT] DISTINCT FROM` in
//! the SET list or in a join's ON clause. The answers are PostgreSQL's.

use crate::e2e_drop_column_920::start;
use crate::e2e_rule_select_rows_920::simple;
use crate::e2e_table_locks_920::unique_dir;

const C: &str = "SELECT string_agg(id || ':' || n, ',' ORDER BY id) FROM c";

const SHAPES: [(&str, &str); 28] = [
    (
        "CREATE TABLE c (id int, n int, f bool, a int); \
         INSERT INTO c VALUES (1, 0, NULL, 1), (2, 0, NULL, 2), (3, 0, NULL, 3); \
         CREATE TABLE c2 (id int); INSERT INTO c2 VALUES (1), (2), (3); \
         CREATE TABLE a (id int); INSERT INTO a VALUES (1), (2); \
         CREATE TABLE b (id int); INSERT INTO b VALUES (2), (3)",
        "C CREATE TABLE\nC INSERT 0 3\nC CREATE TABLE\nC INSERT 0 3\n\
         C CREATE TABLE\nC INSERT 0 2\nC CREATE TABLE\nC INSERT 0 2",
    ),
    (
        "CREATE TABLE d1 (v int, id int); CREATE RULE r1 AS ON INSERT TO d1 DO ALSO \
         UPDATE c SET n = q.x FROM c2 JOIN (SELECT new.v AS x) q ON true \
         WHERE c.id = c2.id AND c2.id = new.id",
        "C CREATE TABLE\nC CREATE RULE",
    ),
    ("INSERT INTO d1 VALUES (10, 1), (20, 2)", "C INSERT 0 2"),
    (C, "T string_agg:25\nD 1:10,2:20,3:0\nC SELECT 1"),
    (
        "CREATE TABLE d2 (v int, id int); CREATE RULE r2 AS ON INSERT TO d2 DO ALSO \
         UPDATE c SET n = coalesce(q.x, -1) \
         FROM c2 LEFT JOIN (SELECT new.v AS x WHERE new.v > 0) q ON true \
         WHERE c.id = c2.id AND c2.id = new.id",
        "C CREATE TABLE\nC CREATE RULE",
    ),
    ("INSERT INTO d2 VALUES (30, 1), (-5, 3)", "C INSERT 0 2"),
    (C, "T string_agg:25\nD 1:30,2:20,3:-1\nC SELECT 1"),
    (
        "CREATE TABLE d3 (v int, id int); CREATE RULE r3 AS ON INSERT TO d3 DO ALSO \
         UPDATE c SET n = q.x FROM c2 CROSS JOIN (SELECT new.v AS x) q \
         WHERE c.id = c2.id AND c2.id = new.id",
        "C CREATE TABLE\nC CREATE RULE",
    ),
    ("INSERT INTO d3 VALUES (40, 2), (50, 3)", "C INSERT 0 2"),
    (C, "T string_agg:25\nD 1:30,2:40,3:50\nC SELECT 1"),
    (
        "CREATE TABLE d4 (v int, id int); CREATE RULE r4 AS ON INSERT TO d4 DO ALSO \
         UPDATE c SET n = q.x + w.y FROM c2, (SELECT new.v AS x) q, (SELECT 1 AS y) w \
         WHERE c.id = c2.id AND c2.id = new.id",
        "C CREATE TABLE\nC CREATE RULE",
    ),
    ("INSERT INTO d4 VALUES (60, 1), (70, 2)", "C INSERT 0 2"),
    (C, "T string_agg:25\nD 1:61,2:71,3:50\nC SELECT 1"),
    (
        "CREATE TABLE d5 (v int, id int); CREATE RULE r5 AS ON INSERT TO d5 DO ALSO \
         UPDATE c SET n = q.x FROM (c2 JOIN (SELECT new.v AS x) q ON true) \
         WHERE c.id = c2.id AND c2.id = new.id",
        "C CREATE TABLE\nC CREATE RULE",
    ),
    ("INSERT INTO d5 VALUES (80, 3)", "C INSERT 0 1"),
    (C, "T string_agg:25\nD 1:61,2:71,3:80\nC SELECT 1"),
    (
        "CREATE TABLE d6 (v int, id int); CREATE RULE r6 AS ON INSERT TO d6 DO ALSO \
         UPDATE c SET n = q.x + w.y \
         FROM c2 JOIN ((SELECT new.v AS x) q CROSS JOIN (SELECT new.id AS y) w) \
         ON w.y = c2.id WHERE c.id = c2.id",
        "C CREATE TABLE\nC CREATE RULE",
    ),
    ("INSERT INTO d6 VALUES (90, 1), (100, 2)", "C INSERT 0 2"),
    (C, "T string_agg:25\nD 1:91,2:102,3:80\nC SELECT 1"),
    // a join with its own USING (id) beside a source reading NEW
    (
        "CREATE TABLE d7 (v int); CREATE RULE r7 AS ON INSERT TO d7 DO INSTEAD \
         DELETE FROM c USING a JOIN b USING (id), (SELECT new.v AS x) q \
         WHERE c.id = q.x AND c.id = a.id",
        "C CREATE TABLE\nC CREATE RULE",
    ),
    ("INSERT INTO d7 VALUES (2), (1)", "C INSERT 0 0"),
    (C, "T string_agg:25\nD 1:91,3:80\nC SELECT 1"),
    // IS DISTINCT FROM in the SET list beside no FROM list
    (
        "CREATE TABLE d8 (id int, a int); CREATE RULE r8 AS ON INSERT TO d8 DO ALSO \
         UPDATE c SET f = new.a IS DISTINCT FROM c.a WHERE c.id = new.id",
        "C CREATE TABLE\nC CREATE RULE",
    ),
    ("INSERT INTO d8 VALUES (1, 1), (3, NULL)", "C INSERT 0 2"),
    (
        "SELECT string_agg(id || ':' || f, ',' ORDER BY id) FROM c",
        "T string_agg:25\nD 1:false,3:true\nC SELECT 1",
    ),
    (
        "CREATE TABLE d9 (id int, a int); CREATE RULE r9 AS ON INSERT TO d9 DO ALSO \
         UPDATE c SET f = new.a IS NOT DISTINCT FROM c.a, n = n + 1 \
         FROM c2 JOIN a ON a.id IS NOT DISTINCT FROM c2.id WHERE c.id = a.id AND c.id = new.id",
        "C CREATE TABLE\nC CREATE RULE",
    ),
    ("INSERT INTO d9 VALUES (1, 5), (3, 3)", "C INSERT 0 2"),
    (
        "SELECT string_agg(id || ':' || n || ':' || f, ',' ORDER BY id) FROM c",
        "T string_agg:25\nD 1:92:false,3:80:true\nC SELECT 1",
    ),
];

#[test]
fn a_rules_sources_read_new_in_every_shape() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for (sql, want) in SHAPES {
        assert_eq!(simple(&mut s, sql), want, "{sql}");
    }
    child.kill().unwrap();
    child.wait().unwrap();
}

/// A scalar subquery after a join's `DISTINCT FROM`, a parenthesized set
/// operation, a parenthesized join in a USING list, and a subquery already
/// written LATERAL. The set operation once failed with 42883: the column
/// of a LATERAL set operation reading an item before it was typed text.
const MORE: [(&str, &str); 17] = [
    (
        "CREATE TABLE c (id int, n int); INSERT INTO c VALUES (1, 0), (2, 0), (3, 0); \
         CREATE TABLE a (id int); INSERT INTO a VALUES (1), (2); \
         CREATE TABLE b (id int); INSERT INTO b VALUES (2), (3)",
        "C CREATE TABLE\nC INSERT 0 3\nC CREATE TABLE\nC INSERT 0 2\n\
         C CREATE TABLE\nC INSERT 0 2",
    ),
    (
        "CREATE TABLE e1 (v int); CREATE RULE s1 AS ON INSERT TO e1 DO ALSO \
         UPDATE c SET n = n + q.x \
         FROM (SELECT new.v AS x) q JOIN a ON a.id IS NOT DISTINCT FROM (SELECT 1) \
         WHERE c.id = a.id",
        "C CREATE TABLE\nC CREATE RULE",
    ),
    ("INSERT INTO e1 VALUES (5), (7)", "C INSERT 0 2"),
    (C, "T string_agg:25\nD 1:5,2:0,3:0\nC SELECT 1"),
    (
        "CREATE TABLE e2 (v int); CREATE RULE s2 AS ON INSERT TO e2 DO ALSO \
         UPDATE c SET n = n + q.x \
         FROM ((SELECT new.v AS x) UNION ALL (SELECT 100)) q WHERE c.id = 3",
        "C CREATE TABLE\nC CREATE RULE",
    ),
    ("INSERT INTO e2 VALUES (1)", "C INSERT 0 1"),
    (C, "T string_agg:25\nD 1:5,2:0,3:1\nC SELECT 1"),
    (
        "CREATE TABLE e3 (v int); CREATE RULE s3 AS ON INSERT TO e3 DO INSTEAD \
         DELETE FROM c USING (a JOIN (SELECT new.v AS x) q ON a.id = q.x) WHERE c.id = a.id",
        "C CREATE TABLE\nC CREATE RULE",
    ),
    ("INSERT INTO e3 VALUES (1), (9)", "C INSERT 0 0"),
    (C, "T string_agg:25\nD 2:0,3:1\nC SELECT 1"),
    (
        "CREATE TABLE e4 (v int); CREATE RULE s4 AS ON INSERT TO e4 DO ALSO \
         UPDATE c SET n = n + q.x FROM b NATURAL JOIN a, LATERAL (SELECT new.v AS x) q \
         WHERE c.id = b.id",
        "C CREATE TABLE\nC CREATE RULE",
    ),
    ("INSERT INTO e4 VALUES (1000)", "C INSERT 0 1"),
    (C, "T string_agg:25\nD 2:1000,3:1\nC SELECT 1"),
    // a LATERAL set operation's column takes its arms' type, not text
    (
        "SELECT n + (SELECT q.x FROM (VALUES (1, 1)) AS v(r, w), \
         LATERAL (SELECT v.w AS x UNION ALL SELECT 100) q LIMIT 1) AS s FROM c ORDER BY id",
        "T s:23\nD 1001\nD 2\nC SELECT 2",
    ),
    // a join inside two pairs of parentheses beside a source reading NEW
    (
        "CREATE TABLE e5 (v int); CREATE RULE s5 AS ON INSERT TO e5 DO ALSO \
         UPDATE c SET n = n + q.x FROM ((a JOIN b ON a.id = b.id)), (SELECT new.v AS x) q \
         WHERE c.id = a.id",
        "C CREATE TABLE\nC CREATE RULE",
    ),
    ("INSERT INTO e5 VALUES (7)", "C INSERT 0 1"),
    (C, "T string_agg:25\nD 2:1007,3:1\nC SELECT 1"),
];

#[test]
fn a_rules_sources_keep_scalar_subqueries_and_set_operations() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for (sql, want) in MORE {
        assert_eq!(simple(&mut s, sql), want, "{sql}");
    }
    child.kill().unwrap();
    child.wait().unwrap();
}
