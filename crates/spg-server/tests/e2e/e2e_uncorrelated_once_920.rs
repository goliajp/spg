//! 9.2.0 — a scalar subquery that reads nothing from the outer row runs
//! once per statement, as PostgreSQL 18.6's InitPlan does: `(SELECT
//! max(id) FROM u)` beside a hundred-row scan scanned u a hundred times.
//! A subquery that does read the outer row, qualified or not, nested or
//! inside a derived table, still answers per row.

use crate::e2e_copy_903::{ok, rows};
use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::unique_dir;

#[test]
fn an_uncorrelated_subquery_runs_once() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE TABLE t (id int, v text)",
        "CREATE TABLE u (id int)",
        "CREATE TABLE u2 (k int, w int)",
        "INSERT INTO t SELECT g, 'x' || g FROM generate_series(1, 100) g",
        "INSERT INTO u SELECT g FROM generate_series(1, 10) g",
        "INSERT INTO u2 SELECT g % 7, g FROM generate_series(1, 50) g",
    ] {
        ok(&mut s, sql);
    }
    let scans = "SELECT seq_scan FROM pg_stat_user_tables WHERE relname = 'u'";
    let before: i64 = rows(&mut s, scans).trim().parse().unwrap();
    // the streaming scan, with no ORDER BY, is the one that re-ran it
    let beside = "SELECT id, (SELECT max(id) FROM u) FROM t";
    assert_eq!(
        rows(&mut s, beside)
            .lines()
            .filter(|l| l.ends_with("|10"))
            .count(),
        100
    );
    let after: i64 = rows(&mut s, scans).trim().parse().unwrap();
    assert_eq!(after - before, 1);
    let first4 = "1|50\n2|44\n3|45\n4|46\n";
    for (sql, want) in [
        (
            "SELECT id, (SELECT max(w) FROM u2 WHERE k = id) FROM t WHERE id < 9",
            "1|50\n2|44\n3|45\n4|46\n5|47\n6|48\n7|\n8|\n",
        ),
        (
            "SELECT id, (SELECT (SELECT max(w) FROM u2 WHERE k = t.id)) FROM t WHERE id < 5",
            first4,
        ),
        (
            "SELECT id, (SELECT x FROM (SELECT length(v) AS x FROM u2 LIMIT 1) d) FROM t \
             WHERE id IN (9, 10)",
            "9|2\n10|3\n",
        ),
        // `v` is t's, two levels out
        (
            "SELECT id, (SELECT count(*) FROM u WHERE EXISTS \
             (SELECT 1 FROM u2 WHERE w = length(v) * 20)) FROM t WHERE id IN (9, 10)",
            "9|10\n10|0\n",
        ),
        (
            "SELECT id, (SELECT count(*) FROM u WHERE u.id IN \
             (SELECT k FROM u2 WHERE w = length(v) * 20)) FROM t WHERE id IN (9, 10)",
            "9|1\n10|0\n",
        ),
        (
            "SELECT id, (SELECT x FROM (SELECT id AS x) d) FROM t WHERE id < 4",
            "1|1\n2|2\n3|3\n",
        ),
        // `id` here is u's own
        (
            "SELECT id, (SELECT max(id) FROM u WHERE id < 5) FROM t WHERE id < 3",
            "1|4\n2|4\n",
        ),
        (
            "SELECT id, (SELECT max(w) FROM u2 WHERE w > id * 5) FROM t WHERE id > 8 AND id < 12",
            "9|50\n10|\n11|\n",
        ),
        (
            "SELECT count(DISTINCT r) FROM (SELECT (SELECT random() FROM u LIMIT 1) AS r FROM t) s",
            "1\n",
        ),
    ] {
        let sorted = |r: &str| {
            let mut l: Vec<String> = r.lines().map(String::from).collect();
            l.sort();
            l
        };
        assert_eq!(sorted(&rows(&mut s, sql)), sorted(want), "{sql}");
    }
    child.kill().unwrap();
    child.wait().unwrap();
}
