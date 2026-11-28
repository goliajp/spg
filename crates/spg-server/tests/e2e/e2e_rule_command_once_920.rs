//! 9.2.0 — a rule's UPDATE or DELETE naming NEW or OLD changes each row it
//! reaches once, by the first affected row that reaches it, as PostgreSQL
//! 18.6's rewrite joining the command to the affected rows does: the command
//! runs as one statement over `(VALUES …)` lists of the rows' images. It ran
//! once per affected row, each run seeing the rows the one before had
//! changed (`UPDATE 6` and 21,22,23 for PostgreSQL's `UPDATE 3` and 11,12,13).
//! The answers are PostgreSQL's.

use crate::e2e_drop_column_920::start;
use crate::e2e_rule_select_rows_920::simple;
use crate::e2e_table_locks_920::unique_dir;

const ONCE: [(&str, &str); 24] = [
    (
        "CREATE TABLE rp (p int); INSERT INTO rp VALUES (1), (2), (3); \
         CREATE TABLE re (e int, t text); INSERT INTO re VALUES (1, 'a'), (2, NULL)",
        "C CREATE TABLE\nC INSERT 0 3\nC CREATE TABLE\nC INSERT 0 2",
    ),
    (
        "CREATE RULE o1 AS ON UPDATE TO re DO INSTEAD UPDATE rp SET p = p + 10 WHERE p >= old.e",
        "C CREATE RULE",
    ),
    ("UPDATE re SET e = e + 5", "C UPDATE 3"),
    (
        "SELECT string_agg(p::text, ',' ORDER BY p) FROM rp",
        "T string_agg:25\nD 11,12,13\nC SELECT 1",
    ),
    ("DROP RULE o1 ON re", "C DROP RULE"),
    (
        "CREATE TABLE lg (n int, s text); INSERT INTO lg VALUES (0, '')",
        "C CREATE TABLE\nC INSERT 0 1",
    ),
    (
        "CREATE RULE o2 AS ON UPDATE TO re DO ALSO \
         UPDATE lg SET n = n + new.e - old.e, s = s || coalesce(old.t, '-')",
        "C CREATE RULE",
    ),
    ("UPDATE re SET e = e * 10", "C UPDATE 2"),
    ("SELECT n, s FROM lg", "T n:23 s:25\nD 9|a\nC SELECT 1"),
    (
        "CREATE RULE o3 AS ON DELETE TO re DO ALSO DELETE FROM rp WHERE p <= old.e",
        "C CREATE RULE",
    ),
    ("DELETE FROM re WHERE e >= 10", "C DELETE 2"),
    (
        "SELECT string_agg(p::text, ',' ORDER BY p) FROM rp",
        "T string_agg:25\nD NULL\nC SELECT 1",
    ),
    (
        "CREATE TABLE rq (q int); INSERT INTO rq VALUES (1), (2), (3); \
         CREATE TABLE rs (s int); INSERT INTO rs VALUES (1), (2), (3)",
        "C CREATE TABLE\nC INSERT 0 3\nC CREATE TABLE\nC INSERT 0 3",
    ),
    (
        "CREATE RULE o4 AS ON UPDATE TO rs WHERE old.s > 1 DO INSTEAD \
         UPDATE rq SET q = q + x.v FROM (VALUES (100)) AS x(v) WHERE q >= old.s",
        "C CREATE RULE",
    ),
    ("UPDATE rs SET s = 0", "C UPDATE 1"),
    (
        "SELECT string_agg(q::text, ',' ORDER BY q) || ' ' || \
         (SELECT string_agg(s::text, ',' ORDER BY s) FROM rs) FROM rq",
        "T ?column?:25\nD 1,102,103 0,2,3\nC SELECT 1",
    ),
    // NEW and OLD of the same row: only 10 - 1 and 20 - 2 match
    (
        "CREATE TABLE rv (v int); INSERT INTO rv VALUES (8), (9), (18), (19); \
         CREATE TABLE rx (e int); INSERT INTO rx VALUES (1), (2)",
        "C CREATE TABLE\nC INSERT 0 4\nC CREATE TABLE\nC INSERT 0 2",
    ),
    (
        "CREATE RULE o5 AS ON UPDATE TO rx DO INSTEAD \
         UPDATE rv SET v = v + 100 WHERE v = new.e - old.e",
        "C CREATE RULE",
    ),
    ("UPDATE rx SET e = e * 10", "C UPDATE 2"),
    (
        "SELECT string_agg(v::text, ',' ORDER BY v) FROM rv",
        "T string_agg:25\nD 8,19,109,118\nC SELECT 1",
    ),
    // an unqualified name is the command's own column, never OLD's
    (
        "CREATE TABLE items (id int, gone bool DEFAULT false); \
         INSERT INTO items VALUES (1), (2), (3)",
        "C CREATE TABLE\nC INSERT 0 3",
    ),
    (
        "CREATE RULE sd AS ON DELETE TO items DO INSTEAD \
         UPDATE items SET gone = true WHERE id = old.id",
        "C CREATE RULE",
    ),
    ("DELETE FROM items WHERE id <= 2", "C DELETE 0"),
    (
        "SELECT string_agg(id || ':' || gone, ',' ORDER BY id) FROM items",
        "T string_agg:25\nD 1:true,2:true,3:false\nC SELECT 1",
    ),
];

#[test]
fn a_rules_update_or_delete_changes_each_row_once() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for (sql, want) in ONCE {
        assert_eq!(simple(&mut s, sql), want, "{sql}");
    }
    child.kill().unwrap();
    child.wait().unwrap();
}
