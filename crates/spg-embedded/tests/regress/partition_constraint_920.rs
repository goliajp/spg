//! 9.2.0 — a row written straight into a partition must fit its bound, as
//! PostgreSQL 18.6 refuses with 23514 `new row for relation … violates
//! partition constraint`: SPG stored it, and a lookup the bound pruned
//! never saw it. A DEFAULT partition holds what no sibling does; a row
//! routed or moved through the parent always fits. Expected values are
//! PostgreSQL 18.6's.

use spg_embedded::Database;

#[test]
fn a_row_written_into_a_partition_must_fit_its_bound() {
    let mut db = Database::open_in_memory();
    for sql in [
        "CREATE TABLE zr (a int, b text) PARTITION BY RANGE (a)",
        "CREATE TABLE zr1 PARTITION OF zr FOR VALUES FROM (0) TO (10)",
        "CREATE TABLE zr2 PARTITION OF zr FOR VALUES FROM (10) TO (20)",
        "CREATE TABLE zl (a int) PARTITION BY LIST (a)",
        "CREATE TABLE zl1 PARTITION OF zl FOR VALUES IN (1, 2)",
        "CREATE TABLE zd (a int) PARTITION BY RANGE (a)",
        "CREATE TABLE zd1 PARTITION OF zd FOR VALUES FROM (0) TO (10)",
        "CREATE TABLE zdd PARTITION OF zd DEFAULT",
        "CREATE TABLE zh (a int) PARTITION BY HASH (a)",
        "CREATE TABLE zh0 PARTITION OF zh FOR VALUES WITH (MODULUS 3, REMAINDER 0)",
    ] {
        db.execute(sql).unwrap_or_else(|e| panic!("{sql}: {e}"));
    }
    let mut wrong = Vec::new();
    for (sql, refused) in [
        (
            "INSERT INTO zr1 VALUES (50, 'x')",
            Some("zr1\" violates partition constraint"),
        ),
        (
            "INSERT INTO zr1 VALUES (NULL, 'n')",
            Some("Failing row contains (null, n)"),
        ),
        ("INSERT INTO zr1 VALUES (5, 'y')", None),
        (
            "UPDATE zr1 SET a = 15",
            Some("Failing row contains (15, y)"),
        ),
        (
            "INSERT INTO zl1 VALUES (3)",
            Some("zl1\" violates partition constraint"),
        ),
        ("INSERT INTO zl1 VALUES (2)", None),
        (
            "INSERT INTO zdd VALUES (5)",
            Some("zdd\" violates partition constraint"),
        ),
        ("INSERT INTO zdd VALUES (50)", None),
        (
            "INSERT INTO zh0 VALUES (3)",
            Some("zh0\" violates partition constraint"),
        ),
        ("INSERT INTO zh0 VALUES (2), (NULL)", None),
        // through the parent the row moves to the partition its key takes
        ("UPDATE zr SET a = 15", None),
    ] {
        match (db.execute(sql), refused) {
            (Ok(_), None) => {}
            (Err(e), Some(want)) if e.to_string().contains(want) => {}
            (got, _) => wrong.push(format!(
                "{sql}: {:?}",
                got.map(|_| ()).map_err(|e| e.to_string())
            )),
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
    let rows = db
        .query("SELECT tableoid::regclass::text, a FROM zr")
        .unwrap();
    assert_eq!(format!("{rows:?}").matches("zr2").count(), 1, "{rows:?}");
}
