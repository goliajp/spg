use crate::common::ChildGuard;
use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::{ok, q, unique_dir};

#[test]
fn jsonb_numeric_equality_groups_distinct_and_joins() {
    let (child, mut client) = start(&unique_dir());
    let _child = ChildGuard(child);
    ok(&mut client, "CREATE TABLE t (id int, v jsonb)");
    ok(
        &mut client,
        "INSERT INTO t VALUES (1, '3'), (2, '3.0'), (3, '1e2'), (4, '100'), \
         (5, '{\"n\":[-0.0]}'), (6, '{\"n\":[0]}'), (7, '\"3\"'), \
         (8, '9007199254740992'), (9, '9007199254740993'), (10, '9007199254740993.0')",
    );
    for (sql, expected) in [
        (
            "SELECT count(*) FROM (SELECT v FROM t GROUP BY v) AS g",
            vec!["6"],
        ),
        ("SELECT count(DISTINCT v) FROM t", vec!["6"]),
        (
            "SELECT a.id, b.id FROM t AS a JOIN t AS b ON a.v = b.v WHERE a.id < b.id ORDER BY a.id",
            vec!["1|2", "3|4", "5|6", "9|10"],
        ),
    ] {
        assert_eq!(ok(&mut client, sql), expected, "{sql}");
    }
}

#[test]
fn jsonb_unique_rejects_equal_numbers_with_different_scales() {
    let (child, mut client) = start(&unique_dir());
    let _child = ChildGuard(child);
    ok(&mut client, "CREATE TABLE t (v jsonb UNIQUE)");
    ok(&mut client, "INSERT INTO t VALUES ('3'), ('1e2'), ('[0]')");
    for sql in [
        "INSERT INTO t VALUES ('3.0')",
        "INSERT INTO t VALUES ('100')",
        "INSERT INTO t VALUES ('[-0.00]')",
    ] {
        let error = q(&mut client, sql).expect_err(sql);
        assert!(error.starts_with("23505 "), "{sql}: {error}");
    }
    ok(&mut client, "INSERT INTO t VALUES ('\"3\"')");
    ok(
        &mut client,
        "INSERT INTO t VALUES ('3.00') ON CONFLICT (v) DO NOTHING",
    );
    assert_eq!(ok(&mut client, "SELECT count(*) FROM t"), ["4"]);
    ok(&mut client, "CREATE TABLE u (v jsonb)");
    ok(&mut client, "CREATE UNIQUE INDEX u_v ON u (v)");
    ok(&mut client, "INSERT INTO u VALUES ('[3.0]')");
    let error = q(&mut client, "INSERT INTO u VALUES ('[3]')").expect_err("duplicate jsonb key");
    assert!(error.starts_with("23505 "), "{error}");
}
