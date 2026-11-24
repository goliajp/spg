//! 9.2.0 — where PostgreSQL 18.6 points a call or a list an INSERT, UPDATE,
//! DELETE or MERGE may not have; and a query in RETURNING in a transaction.

use crate::e2e_drop_column_920::{one, start};
use crate::e2e_error_position_900::refused;
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn each_is_pointed_at() {
    let (child, mut s) = start(&unique_dir());
    let _guard = crate::common::ChildGuard(child);
    ok(&mut s, "CREATE TABLE j (id int PRIMARY KEY, n int)");
    let cases = [
        ("UPDATE j SET n = 1 RETURNING max(n)", "max"),
        ("WITH w AS (SELECT max(1)) UPDATE j SET n = max(n)", "max"),
        ("UPDATE j SET n = rank() OVER ()", "rank"),
        ("UPDATE j SET n = generate_series(1, 2)", "generate_series"),
        (
            "INSERT INTO j VALUES (1, 2) RETURNING row_number() OVER ()",
            "row_number",
        ),
        ("INSERT INTO j VALUES (max(1), 2)", "max"),
        (
            "INSERT INTO j VALUES (1, unnest(ARRAY[1])), (2, 3)",
            "unnest",
        ),
        ("INSERT INTO j VALUES (1, 2, 33)", "33"),
        ("INSERT INTO j VALUES (1, 2), (34, 4, 5)", "34"),
        ("INSERT INTO j (id, n) VALUES (1)", "n)"),
        ("INSERT INTO j SELECT 1, 2, 35", "35"),
        (
            "MERGE INTO j USING (SELECT count(1)) s(k) ON id = k WHEN MATCHED AND count(*) > 1 THEN DELETE",
            "count",
        ),
        (
            "MERGE INTO j USING (VALUES (1)) s(k) ON id = k WHEN NOT MATCHED THEN INSERT VALUES (sum(k), 1)",
            "sum",
        ),
    ];
    for (sql, at) in cases {
        let (_, _, position) = refused(&mut s, sql);
        assert_eq!(
            position,
            Some((sql.rfind(at).unwrap() + 1).to_string()),
            "{sql}"
        );
    }
}

#[test]
fn a_query_in_returning_reads_the_transactions_own_past() {
    let (child, mut s) = start(&unique_dir());
    let _guard = crate::common::ChildGuard(child);
    for sql in [
        "CREATE TABLE j (id int PRIMARY KEY, n int)",
        "INSERT INTO j VALUES (1, 10), (2, 20)",
        "BEGIN",
        "UPDATE j SET n = 6 WHERE id = 1",
    ] {
        ok(&mut s, sql);
    }
    let sql = "UPDATE j SET n = 7 WHERE id = 1 RETURNING (SELECT n FROM j WHERE id = 1)";
    assert_eq!(one(&mut s, sql), "6");
    let sql = "INSERT INTO j VALUES (8, 8) RETURNING (SELECT count(*) FROM j)";
    assert_eq!(one(&mut s, sql), "2");
    ok(&mut s, "SAVEPOINT a");
    let sql = "DELETE FROM j WHERE id = 8 RETURNING (SELECT count(*) FROM j)";
    assert_eq!(one(&mut s, sql), "3");
    ok(&mut s, "ROLLBACK TO a");
    assert_eq!(one(&mut s, "SELECT count(*) FROM j"), "3");
    ok(&mut s, "COMMIT");
    assert_eq!(one(&mut s, "SELECT sum(n) FROM j"), "35");
}
