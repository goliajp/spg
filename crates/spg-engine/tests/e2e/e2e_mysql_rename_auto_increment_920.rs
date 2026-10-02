//! 9.2.0 — a renamed MySQL table keeps counting where it was, and its
//! AUTO_INCREMENT column still has no default, in `information_schema` or
//! in `SHOW CREATE TABLE`. Expected values are MySQL
//! 9.7.2's for the same statements.

use spg_engine::{Engine, QueryResult};

fn cells(e: &mut Engine, sql: &str) -> Vec<String> {
    let QueryResult::Rows { rows, .. } = e.execute(sql).unwrap() else {
        panic!("expected rows from {sql}");
    };
    rows.iter()
        .map(|r| {
            r.values
                .iter()
                .map(|v| match v {
                    spg_storage::Value::Null => "NULL".to_string(),
                    spg_storage::Value::Text(t) => t.to_string(),
                    spg_storage::Value::Int(n) => n.to_string(),
                    spg_storage::Value::BigInt(n) => n.to_string(),
                    o => panic!("{o:?}"),
                })
                .collect::<Vec<_>>()
                .join("|")
        })
        .collect()
}

#[test]
fn a_renamed_table_keeps_its_auto_increment() {
    let mut e = Engine::new();
    e.set_mysql_dialect(true);
    for sql in [
        "CREATE TABLE t (id INT AUTO_INCREMENT PRIMARY KEY, v INT)",
        "INSERT INTO t (v) VALUES (1)",
        "ALTER TABLE t RENAME TO t2",
        "INSERT INTO t2 (v) VALUES (2)",
        "CREATE TABLE u (id INT AUTO_INCREMENT PRIMARY KEY, v INT)",
        "RENAME TABLE u TO u2",
        "INSERT INTO u2 (v) VALUES (1)",
    ] {
        e.execute(sql).unwrap();
    }
    assert_eq!(
        cells(&mut e, "SELECT id, v FROM t2 ORDER BY v"),
        ["1|1", "2|2"]
    );
    assert_eq!(cells(&mut e, "SELECT id FROM u2"), ["1"]);
    assert_eq!(
        cells(
            &mut e,
            "SELECT column_default, extra FROM information_schema.columns \
             WHERE table_name IN ('t2', 'u2') AND column_name = 'id'"
        ),
        ["NULL|auto_increment", "NULL|auto_increment"]
    );
    let show = cells(&mut e, "SHOW CREATE TABLE t2");
    assert!(
        show[0].contains("\n  `id` int NOT NULL AUTO_INCREMENT,\n"),
        "{show:?}"
    );
}
