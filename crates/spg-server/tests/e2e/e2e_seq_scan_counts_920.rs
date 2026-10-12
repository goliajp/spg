//! 9.2.0 — `pg_stat_user_tables.seq_scan` counts one per sequential scan
//! of a table, as on PostgreSQL 18.6. COPY TO, a CTE, both sides of a
//! hash join, an anti-join count, an integer-key sort and a scan with a
//! scalar subquery in its select list counted nothing, and FOR UPDATE
//! counted twice.

use crate::e2e_copy_903::{ok, rows, run};
use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::unique_dir;

#[test]
fn each_sequential_scan_counts_once() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    ok(&mut s, "CREATE TABLE t (id int NOT NULL, v text)");
    ok(&mut s, "CREATE TABLE u (id int)");
    ok(
        &mut s,
        "INSERT INTO t SELECT g, 'x' || g FROM generate_series(1, 100) g",
    );
    ok(
        &mut s,
        "INSERT INTO u SELECT g FROM generate_series(1, 10) g",
    );
    let counts = "SELECT relname, seq_scan FROM pg_stat_user_tables \
                  WHERE relname IN ('t', 'u') ORDER BY 1";
    let scans = |s: &mut std::net::TcpStream| -> Vec<i64> {
        rows(s, counts)
            .lines()
            .map(|l| l.split('|').nth(1).unwrap().parse().unwrap())
            .collect()
    };
    for (sql, t, u) in [
        ("COPY t TO STDOUT", 1, 0),
        ("COPY (SELECT id FROM t WHERE id < 3) TO STDOUT", 1, 0),
        ("WITH c AS (SELECT * FROM t) SELECT count(*) FROM c", 1, 0),
        ("SELECT count(*) FROM t JOIN u USING (id)", 1, 1),
        (
            "SELECT count(*) FROM u LEFT JOIN t ON t.id = u.id WHERE t.id IS NULL",
            1,
            1,
        ),
        ("SELECT id FROM t WHERE id > 97 ORDER BY id", 1, 0),
        ("SELECT DISTINCT id FROM t WHERE id > 97 ORDER BY id", 1, 0),
        ("SELECT id FROM t WHERE id < 3 FOR UPDATE", 1, 0),
        (
            "SELECT count(*) FROM t a JOIN t b ON a.id = b.id WHERE a.id < 5",
            2,
            0,
        ),
        (
            "SELECT id, (SELECT max(id) FROM u) FROM t WHERE id < 2",
            1,
            1,
        ),
    ] {
        let before = scans(&mut s);
        let r = run(&mut s, sql, "");
        assert!(r.error.is_none(), "{sql}: {:?}", r.error);
        let after = scans(&mut s);
        assert_eq!(
            (after[0] - before[0], after[1] - before[1]),
            (t, u),
            "{sql}"
        );
    }
    child.kill().unwrap();
    child.wait().unwrap();
}
