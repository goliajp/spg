//! 9.2.0 — an arm of a set operation after the first reads a partitioned
//! table's or an inheritance parent's rows; it read none of them, or the
//! parent's alone. Expected values are PostgreSQL 18.6's.

use crate::e2e_fk_internal_triggers_920::run;
use spg_engine::Engine;

#[test]
fn every_arm_reads_the_partitions() {
    let mut e = Engine::new();
    for sql in [
        "CREATE TABLE p (a int) PARTITION BY LIST (a)",
        "CREATE TABLE p1 PARTITION OF p FOR VALUES IN (1)",
        "INSERT INTO p VALUES (1)",
        "CREATE TABLE tb (a int)",
        "CREATE TABLE tbc () INHERITS (tb)",
        "INSERT INTO tb VALUES (1)",
        "INSERT INTO tbc VALUES (2)",
        "CREATE TABLE ua (x int)",
        "INSERT INTO ua VALUES (1)",
        "CREATE VIEW uv AS SELECT 9 AS a UNION ALL SELECT * FROM p",
    ] {
        e.execute(sql).unwrap();
    }
    for (sql, want) in [
        ("SELECT 5 UNION ALL SELECT * FROM p", "5\n1"),
        ("SELECT * FROM p UNION ALL SELECT * FROM p", "1\n1"),
        ("SELECT 5 UNION ALL SELECT a FROM p WHERE a = 1", "5\n1"),
        (
            "SELECT 5 UNION ALL SELECT x.a FROM p x JOIN p y USING (a)",
            "5\n1",
        ),
        ("SELECT 5 UNION ALL SELECT count(*) FROM p", "5\n1"),
        (
            "SELECT 5 UNION ALL SELECT 6 UNION ALL SELECT * FROM p",
            "5\n6\n1",
        ),
        ("SELECT 1 INTERSECT SELECT * FROM p", "1"),
        ("SELECT 1 EXCEPT SELECT * FROM p", ""),
        (
            "SELECT 5 UNION ALL SELECT a FROM p WHERE a = (SELECT max(a) FROM p)",
            "5\n1",
        ),
        (
            "WITH q AS (SELECT 5 UNION ALL SELECT * FROM p) SELECT * FROM q",
            "5\n1",
        ),
        ("SELECT 5 UNION ALL SELECT a FROM ONLY p", "5"),
        ("SELECT * FROM uv", "9\n1"),
        (
            "SELECT a FROM tb UNION ALL SELECT a FROM tb ORDER BY a",
            "1\n1\n2\n2",
        ),
        (
            "SELECT 5 UNION ALL SELECT ua.x FROM ua JOIN ua b ON ua.ctid = b.ctid",
            "5\n1",
        ),
        ("SELECT 5 UNION ALL SELECT * FROM p ORDER BY 1 LIMIT 1", "1"),
    ] {
        assert_eq!(run(&mut e, sql), want, "{sql}");
    }
    e.execute("INSERT INTO ua SELECT 8 UNION ALL SELECT a FROM p")
        .unwrap();
    assert_eq!(run(&mut e, "SELECT x FROM ua ORDER BY 1"), "1\n1\n8");
}
