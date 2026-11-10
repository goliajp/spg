//! 9.2.0 — in a database made by CREATE DATABASE a partitioned table
//! routes its rows, detaches a partition and reports `tableoid` as in the
//! datadir's own. A partition there records its parent by key, which
//! every INSERT compared with the name as written (`no partition of
//! relation "pt" found for row`), and `tableoid` looked the written name
//! up as a key, answering 0. Answers are PostgreSQL 18.6's.

use spg_embedded::Database;
use spg_storage::Value;

fn rows(db: &mut Database, sql: &str) -> Vec<String> {
    db.query(sql)
        .unwrap_or_else(|e| panic!("{sql}: {e}"))
        .into_iter()
        .map(|r| {
            r.iter()
                .map(|v| match v {
                    Value::Text(s) => s.to_string(),
                    other => spg_engine::eval::value_to_text(other),
                })
                .collect::<Vec<_>>()
                .join("|")
        })
        .collect()
}

#[test]
fn partitions_route_and_name_themselves_in_both_databases() {
    let mut db = Database::open_in_memory();
    db.execute("CREATE DATABASE x1").unwrap();
    for database in ["postgres", "x1"] {
        db.execute(&format!("SET spg.database = '{database}'"))
            .unwrap();
        for sql in [
            "CREATE TABLE pt (a int, b int) PARTITION BY RANGE (a)",
            "CREATE TABLE pt1 PARTITION OF pt FOR VALUES FROM (0) TO (10)",
            "CREATE TABLE pt2 PARTITION OF pt FOR VALUES FROM (10) TO (20) PARTITION BY LIST (b)",
            "CREATE TABLE pt2a PARTITION OF pt2 FOR VALUES IN (1)",
            "CREATE TABLE ptd PARTITION OF pt DEFAULT",
            "INSERT INTO pt VALUES (1, 1), (11, 1), (50, 0)",
            "UPDATE pt SET a = 15 WHERE a = 1",
            "CREATE TABLE hp (a int) PARTITION BY HASH (a)",
            "CREATE TABLE hp0 PARTITION OF hp FOR VALUES WITH (MODULUS 2, REMAINDER 0)",
            "CREATE TABLE hp1 PARTITION OF hp FOR VALUES WITH (MODULUS 2, REMAINDER 1)",
            "INSERT INTO hp SELECT generate_series(1, 10)",
            "CREATE SCHEMA s",
            "CREATE TABLE s.u (a int)",
            "INSERT INTO s.u VALUES (1)",
        ] {
            db.execute(sql)
                .unwrap_or_else(|e| panic!("{database}: {sql}: {e}"));
        }
        assert_eq!(
            rows(
                &mut db,
                "SELECT tableoid::regclass, a, b FROM pt ORDER BY a"
            ),
            ["pt2a|11|1", "pt2a|15|1", "ptd|50|0"],
            "{database}"
        );
        assert_eq!(
            rows(
                &mut db,
                "SELECT tableoid::regclass, count(*) FROM hp GROUP BY 1 ORDER BY 1"
            ),
            ["hp0|2", "hp1|8"],
            "{database}"
        );
        db.execute("ALTER TABLE pt DETACH PARTITION ptd")
            .unwrap_or_else(|e| panic!("{database}: {e}"));
        assert_eq!(
            rows(&mut db, "SELECT count(*) FROM pt"),
            ["2"],
            "{database}"
        );
        assert_eq!(
            rows(
                &mut db,
                "SELECT x.tableoid::regclass, y.tableoid::regclass FROM ptd x, s.u y"
            ),
            ["ptd|s.u"],
            "{database}"
        );
        assert_eq!(
            rows(
                &mut db,
                "UPDATE ptd SET a = 51 RETURNING tableoid::regclass, a"
            ),
            ["ptd|51"],
            "{database}"
        );
    }
}
