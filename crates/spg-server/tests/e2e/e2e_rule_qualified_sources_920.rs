//! 9.2.0 — a rule command reading a relation written with its schema by
//! its bare name (`UPDATE lg … FROM s.a WHERE a.x = new.x`, `DELETE … USING
//! s.a`, `SELECT a.x FROM s.a`) runs when the rule fires, as on PostgreSQL
//! 18.6. SPG ran a rule's commands without the pass that reads `a` as
//! `s.a`, so each such rule failed with missing FROM-clause entry for table
//! "a" (42P01); a DELETE's USING list was not read that way even in a
//! client's statement. NEW inside a subquery in the FROM list failed the
//! same way, and a RETURNING list in an ALSO or conditional rule was
//! accepted. The answers are PostgreSQL's, after restarts too.

use crate::e2e_drop_column_920::{across_restarts, start};
use crate::e2e_rule_select_rows_920::simple;
use crate::e2e_table_locks_920::unique_dir;

const CASES: [(&str, &str); 18] = [
    (
        "CREATE SCHEMA s; CREATE TABLE s.a (x int); INSERT INTO s.a VALUES (1), (2); \
         CREATE TABLE lg (x int, n int); INSERT INTO lg VALUES (1, 0), (2, 0), (3, 0)",
        "C CREATE SCHEMA\nC CREATE TABLE\nC INSERT 0 2\nC CREATE TABLE\nC INSERT 0 3",
    ),
    (
        "DELETE FROM lg USING s.a WHERE a.x = 3 - 2 AND lg.x = a.x",
        "C DELETE 1",
    ),
    ("INSERT INTO lg VALUES (1, 0)", "C INSERT 0 1"),
    (
        "CREATE TABLE b (x int); CREATE RULE ru AS ON INSERT TO b DO ALSO \
         UPDATE lg SET n = lg.n + 1 FROM s.a WHERE a.x = new.x AND lg.x = a.x",
        "C CREATE TABLE\nC CREATE RULE",
    ),
    ("INSERT INTO b VALUES (1), (2)", "C INSERT 0 2"),
    (
        "CREATE TABLE e (x int); CREATE RULE re AS ON INSERT TO e DO INSTEAD \
         UPDATE lg SET n = a.x * 10 + new.x FROM s.a WHERE lg.x = a.x",
        "C CREATE TABLE\nC CREATE RULE",
    ),
    ("INSERT INTO e VALUES (5)", "C INSERT 0 0"),
    (
        "CREATE TABLE c (x int); CREATE RULE rd AS ON INSERT TO c DO ALSO \
         DELETE FROM lg USING s.a WHERE a.x = new.x AND lg.x = a.x",
        "C CREATE TABLE\nC CREATE RULE",
    ),
    ("INSERT INTO c VALUES (2)", "C INSERT 0 1"),
    (
        "SELECT string_agg(x || ':' || n, ',' ORDER BY x) FROM lg",
        "T string_agg:25\nD 1:15,3:0\nC SELECT 1",
    ),
    (
        "CREATE TABLE f (x int); CREATE RULE rs AS ON INSERT TO f DO ALSO \
         SELECT a.x FROM s.a WHERE a.x = new.x",
        "C CREATE TABLE\nC CREATE RULE",
    ),
    (
        "CREATE TABLE d (v int, id int); CREATE TABLE tgt (id int, v int); \
         INSERT INTO tgt VALUES (1, 0), (2, 0)",
        "C CREATE TABLE\nC CREATE TABLE\nC INSERT 0 2",
    ),
    (
        "CREATE RULE r4 AS ON INSERT TO d DO ALSO \
         UPDATE tgt SET v = q.x FROM (SELECT new.v * 3 AS x) q WHERE tgt.id = new.id",
        "C CREATE RULE",
    ),
    ("INSERT INTO d VALUES (5, 2), (6, 1)", "C INSERT 0 2"),
    (
        "SELECT string_agg(id || ':' || v, ',' ORDER BY id) FROM tgt",
        "T string_agg:25\nD 1:18,2:15\nC SELECT 1",
    ),
    (
        "CREATE RULE r5 AS ON INSERT TO d DO ALSO UPDATE lg SET n = 1 RETURNING lg.x",
        "E 0A000",
    ),
    (
        "CREATE RULE r5 AS ON INSERT TO d WHERE new.v > 0 DO INSTEAD \
         UPDATE lg SET n = 1 RETURNING lg.x, lg.n",
        "E 0A000",
    ),
    (
        "CREATE RULE r5 AS ON INSERT TO d DO INSTEAD \
         (UPDATE lg SET n = 1 RETURNING lg.x, lg.n; UPDATE lg SET n = 2 RETURNING lg.x, lg.n)",
        "E 0A000",
    ),
];

#[test]
fn a_rule_reads_a_relation_written_with_its_schema_by_its_bare_name() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    for (sql, want) in CASES {
        assert_eq!(simple(&mut s, sql), want, "{sql}");
    }
    // the rule's rows, ahead of the statement's own tag
    let fired = simple(&mut s, "INSERT INTO f VALUES (2)");
    assert!(fired.starts_with("T x:23\nD 2\n"), "{fired}");
    assert!(fired.ends_with("\nC INSERT 0 1"), "{fired}");
    let mut child = across_restarts(&dir, child, |s| {
        assert_eq!(
            simple(s, "INSERT INTO lg VALUES (2, 0); INSERT INTO b VALUES (2)"),
            "C INSERT 0 1\nC INSERT 0 1"
        );
        assert_eq!(simple(s, "INSERT INTO c VALUES (2)"), "C INSERT 0 1");
        assert_eq!(
            simple(
                s,
                "SELECT string_agg(x || ':' || n, ',' ORDER BY x) FROM lg"
            ),
            "T string_agg:25\nD 1:15,3:0\nC SELECT 1"
        );
    });
    child.kill().unwrap();
    child.wait().unwrap();
}

/// A source naming NEW or OLD changes each target row once, by the first
/// rule row that reaches it, as PostgreSQL's single rewritten statement does.
const ONCE: [(&str, &str); 15] = [
    (
        "CREATE TABLE d (v int); CREATE TABLE c (id int, n int); \
         INSERT INTO c VALUES (1, 0), (2, 0), (3, 0)",
        "C CREATE TABLE\nC CREATE TABLE\nC INSERT 0 3",
    ),
    (
        "CREATE RULE r AS ON INSERT TO d DO ALSO \
         UPDATE c SET n = c.n + q.x FROM (SELECT new.v AS x) q WHERE c.id = 1",
        "C CREATE RULE",
    ),
    ("INSERT INTO d VALUES (1), (2)", "C INSERT 0 2"),
    (
        "CREATE TABLE d2 (v int); CREATE RULE r2 AS ON INSERT TO d2 DO INSTEAD \
         UPDATE c SET n = c.n + q.x FROM (SELECT new.v AS x) q WHERE c.id = 1",
        "C CREATE TABLE\nC CREATE RULE",
    ),
    ("INSERT INTO d2 VALUES (10), (20)", "C INSERT 0 0"),
    (
        "CREATE TABLE d3 (v int); CREATE RULE r3 AS ON INSERT TO d3 DO INSTEAD \
         UPDATE c SET n = c.n + q.x FROM (SELECT new.v AS x) q WHERE c.id = q.x",
        "C CREATE TABLE\nC CREATE RULE",
    ),
    ("INSERT INTO d3 VALUES (2), (3), (3)", "C INSERT 0 0"),
    (
        "SELECT string_agg(id || ':' || n, ',' ORDER BY id) FROM c",
        "T string_agg:25\nD 1:11,2:2,3:3\nC SELECT 1",
    ),
    (
        "CREATE TABLE d4 (v int); CREATE RULE r4 AS ON INSERT TO d4 DO INSTEAD \
         DELETE FROM c USING (SELECT new.v AS x) q WHERE c.id = q.x",
        "C CREATE TABLE\nC CREATE RULE",
    ),
    ("INSERT INTO d4 VALUES (3), (3), (9)", "C INSERT 0 0"),
    (
        "CREATE TABLE e (k int, v int); INSERT INTO e VALUES (1, 5), (2, 6); \
         CREATE RULE r5 AS ON UPDATE TO e DO ALSO UPDATE c SET n = c.n + q.x - q.y \
         FROM (SELECT new.v AS x, old.v AS y) q WHERE c.id = 1",
        "C CREATE TABLE\nC INSERT 0 2\nC CREATE RULE",
    ),
    ("UPDATE e SET v = v + 100", "C UPDATE 2"),
    (
        "SELECT string_agg(id || ':' || n, ',' ORDER BY id) FROM c",
        "T string_agg:25\nD 1:111,2:2\nC SELECT 1",
    ),
    (
        "CREATE TABLE d6 (v int); CREATE RULE r6 AS ON INSERT TO d6 DO INSTEAD \
         UPDATE c SET n = q.x FROM (SELECT new.v AS x) q, (SELECT 1 AS one) z \
         WHERE c.id = z.one; INSERT INTO d6 VALUES (7), (8)",
        "C CREATE TABLE\nC CREATE RULE\nC INSERT 0 0",
    ),
    (
        "SELECT string_agg(id || ':' || n, ',' ORDER BY id) FROM c",
        "T string_agg:25\nD 1:7,2:2\nC SELECT 1",
    ),
];

#[test]
fn a_source_naming_new_changes_each_target_row_once() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for (sql, want) in ONCE {
        assert_eq!(simple(&mut s, sql), want, "{sql}");
    }
    // NEW and OLD read together in a source: each row's own pair only
    assert_eq!(
        simple(
            &mut s,
            "CREATE TABLE c9 (id int, n int); \
             INSERT INTO c9 SELECT g, 0 FROM generate_series(4, 7) g; \
             CREATE TABLE e9 (k int, v int); INSERT INTO e9 VALUES (1, 5), (2, 6); \
             CREATE RULE r9 AS ON UPDATE TO e9 DO ALSO UPDATE c9 SET n = c9.n + 1 \
             FROM (SELECT new.v - old.v AS d) q WHERE c9.id = q.d; \
             UPDATE e9 SET v = v * 2; \
             SELECT string_agg(id || ':' || n, ',' ORDER BY id) FROM c9"
        ),
        "C CREATE TABLE\nC INSERT 0 4\nC CREATE TABLE\nC INSERT 0 2\nC CREATE RULE\n\
         C UPDATE 2\nT string_agg:25\nD 4:0,5:1,6:1,7:0\nC SELECT 1"
    );
    child.kill().unwrap();
    child.wait().unwrap();
}
