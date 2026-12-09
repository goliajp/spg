//! 9.2.0 — a function in FROM named like a stored table reads its own
//! rows. The shortcuts for count(*), an indexed WHERE, a window, a
//! correlated EXISTS and a scalar subquery took a `ROWS FROM` list, a
//! scalar function or `jsonb_each_text` aliased `r` for the table `r` and
//! answered from the table's rows. Expected answers are PostgreSQL 18.6's.

use crate::e2e_drop_column_920::start;
use crate::e2e_rule_select_rows_920::simple;
use crate::e2e_table_locks_920::unique_dir;

const RF: &str = "ROWS FROM (generate_series(1, 3)) AS r(g)";

const STEPS: &[(&str, &str)] = &[
    (
        "CREATE TABLE r (g int PRIMARY KEY, h int); \
         INSERT INTO r SELECT i, i FROM generate_series(100, 120) i; \
         CREATE INDEX r_h ON r (h)",
        "C CREATE TABLE\nC INSERT 0 21\nC CREATE INDEX",
    ),
    (
        "SELECT g FROM {RF} WHERE g > 1",
        "T g:23\nD 2\nD 3\nC SELECT 2",
    ),
    ("SELECT g FROM {RF} WHERE g = 2", "T g:23\nD 2\nC SELECT 1"),
    ("SELECT g FROM {RF} WHERE g = 110", "T g:23\nC SELECT 0"),
    ("SELECT count(*) FROM {RF}", "T count:20\nD 3\nC SELECT 1"),
    (
        "SELECT count(*) FROM {RF} WHERE g IN (SELECT 2)",
        "T count:20\nD 1\nC SELECT 1",
    ),
    (
        "SELECT count(*) FROM ROWS FROM (generate_series(1, 3)) WITH ORDINALITY AS r(g, n)",
        "T count:20\nD 3\nC SELECT 1",
    ),
    (
        "SELECT count(*) FROM upper('x') AS r",
        "T count:20\nD 1\nC SELECT 1",
    ),
    (
        "SELECT count(*) FROM jsonb_each_text('{\"a\":\"1\"}') AS r",
        "T count:20\nD 1\nC SELECT 1",
    ),
    (
        "SELECT (SELECT count(*) FROM {RF})",
        "T count:20\nD 3\nC SELECT 1",
    ),
    (
        "SELECT (SELECT g FROM {RF} WHERE g = 2)",
        "T g:23\nD 2\nC SELECT 1",
    ),
    (
        "SELECT x FROM (VALUES (1), (110), (3)) v(x) \
         WHERE EXISTS (SELECT 1 FROM {RF} WHERE r.g = v.x) ORDER BY x",
        "T x:23\nD 1\nD 3\nC SELECT 2",
    ),
    (
        "SELECT g, sum(g) OVER () FROM {RF} WHERE g > 1 ORDER BY g",
        "T g:23 sum:20\nD 2|5\nD 3|5\nC SELECT 2",
    ),
];

#[test]
fn a_function_named_like_a_table_reads_its_own_rows() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for (sql, want) in STEPS {
        let sql = sql.replace("{RF}", RF);
        assert_eq!(simple(&mut s, &sql), *want, "{sql}");
    }
    child.kill().unwrap();
    child.wait().unwrap();
}
