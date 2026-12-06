//! 9.2.0 — a partition that is partitioned in turn, and partition keys
//! given as typed dates or as COPY's quoted text.
//!
//! `CREATE TABLE … PARTITION OF … PARTITION BY …` was a syntax error, and
//! a table that was partitioned could not be attached as a partition. A
//! date-range partitioned table refused every typed date (`'…'::date`,
//! `DATE '…'`), and COPY into an integer-LIST partitioned table refused
//! every row, as the key was compared before taking the column's type.
//! Expected values are PostgreSQL 18.6's.

use crate::e2e_drop_column_920::{across_restarts, err, reconnect, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn partition_root_resolves_a_regclass_argument() {
    use crate::e2e_copy_903::rows;

    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _child = crate::common::ChildGuard(child);
    for sql in [
        "CREATE TABLE p (a int) PARTITION BY RANGE (a)",
        "CREATE TABLE p1 PARTITION OF p FOR VALUES FROM (0) TO (10)",
        "CREATE TABLE ordinary (a int)",
    ] {
        ok(&mut s, sql);
    }
    for sql in [
        "SELECT pg_partition_root('nosuch_tbl')",
        "SELECT * FROM pg_partition_ancestors('nosuch_tbl')",
        "SELECT * FROM pg_partition_tree('nosuch_tbl')",
    ] {
        assert_eq!(
            err(&mut s, sql),
            "42P01 relation \"nosuch_tbl\" does not exist",
            "{sql}"
        );
    }
    assert_eq!(
        rows(
            &mut s,
            concat!(
                "SELECT pg_partition_root('p1'), pg_partition_root('p1'::regclass), ",
                "pg_partition_root('ordinary'), pg_partition_root('0'), ",
                "pg_partition_root(NULL), pg_partition_root(0::regclass)"
            )
        ),
        "p|p||||\n"
    );
}

#[test]
fn rows_route_down_every_level() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let data = dir.join("rows.tsv");
    std::fs::write(&data, "2\t2026-08-01\tn\n1\t2026-01-01\to\n").unwrap();
    for sql in [
        "CREATE TABLE q (k int, d date, v text) PARTITION BY LIST (k)",
        "CREATE TABLE q1 PARTITION OF q FOR VALUES IN (1)",
        "CREATE TABLE q2 PARTITION OF q FOR VALUES IN (2) PARTITION BY RANGE (d)",
        "CREATE TABLE q2a PARTITION OF q2 FOR VALUES FROM ('2026-01-01') TO ('2026-07-01')",
        "CREATE TABLE q2b PARTITION OF q2 FOR VALUES FROM ('2026-07-01') TO ('2027-01-01')",
        "INSERT INTO q VALUES (1, '2026-03-01', 'a'), (2, '2026-03-01', 'b'), (2, '2026-09-01', 'c')",
        "INSERT INTO q VALUES (2, DATE '2026-02-01', 'd'), (2, '2026-10-01'::date, 'e')",
        &format!("COPY q FROM '{}'", data.display()),
        "UPDATE q SET k = 2 WHERE v = 'o'",
        "UPDATE q SET d = '2026-08-01' WHERE v = 'b'",
    ] {
        ok(&mut s, sql);
    }
    let e = err(&mut s, "INSERT INTO q VALUES (2, '2028-01-01', 'x')");
    assert!(
        e.contains("no partition of relation \"q2\" found for row"),
        "{e}"
    );
    let mut child = across_restarts(&dir, child, |s| {
        for (sql, want) in [
            (
                "SELECT tableoid::regclass, * FROM q ORDER BY v",
                vec![
                    "q1|1|2026-03-01|a",
                    "q2b|2|2026-08-01|b",
                    "q2b|2|2026-09-01|c",
                    "q2a|2|2026-02-01|d",
                    "q2b|2|2026-10-01|e",
                    "q2b|2|2026-08-01|n",
                    "q2a|2|2026-01-01|o",
                ],
            ),
            ("SELECT count(*) FROM q2", vec!["6"]),
            (
                "SELECT v FROM q WHERE k = 2 AND d < '2026-03-01' ORDER BY v",
                vec!["d", "o"],
            ),
            (
                "SELECT relname, relkind, relispartition FROM pg_class \
                 WHERE relname LIKE 'q%' ORDER BY relname",
                vec!["q|p|f", "q1|r|t", "q2|p|t", "q2a|r|t", "q2b|r|t"],
            ),
            (
                "SELECT relid, parentrelid, isleaf, level FROM pg_partition_tree('q') ORDER BY relid::text",
                vec![
                    "q|NULL|f|0",
                    "q1|q|t|1",
                    "q2|q|f|1",
                    "q2a|q2|t|2",
                    "q2b|q2|t|2",
                ],
            ),
            (
                "SELECT pg_get_partkeydef('q2'::regclass), pg_get_expr(relpartbound, oid) \
                 FROM pg_class WHERE relname = 'q2'",
                vec!["RANGE (d)|FOR VALUES IN (2)"],
            ),
        ] {
            assert_eq!(ok(s, sql), want, "{sql}");
        }
    });
    let mut s = reconnect(&dir);
    for sql in [
        "CREATE TABLE q3 (k int, d date, v text) PARTITION BY RANGE (d)",
        "CREATE TABLE q3a PARTITION OF q3 FOR VALUES FROM ('2026-01-01') TO ('2027-01-01')",
        "ALTER TABLE q ATTACH PARTITION q3 FOR VALUES IN (3)",
        "INSERT INTO q VALUES (3, '2026-05-05', 'p')",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(
        ok(&mut s, "SELECT tableoid::regclass, v FROM q WHERE k = 3"),
        ["q3a|p"]
    );
    ok(&mut s, "ALTER TABLE q DETACH PARTITION q2");
    assert_eq!(ok(&mut s, "SELECT count(*) FROM q"), ["2"]);
    assert_eq!(
        ok(
            &mut s,
            "SELECT relkind, relispartition FROM pg_class WHERE relname = 'q2'"
        ),
        ["p|f"]
    );
    ok(&mut s, "DROP TABLE q");
    assert_eq!(
        ok(
            &mut s,
            "SELECT relname FROM pg_class WHERE relname LIKE 'q%' ORDER BY 1"
        ),
        ["q2", "q2a", "q2b"]
    );
    child.kill().unwrap();
    child.wait().unwrap();
}
