//! 9.2.0 — a row holding an array of more than 65535 elements survives a
//! checkpoint and a reopen. Writing one into a snapshot panicked: on 9.1.0
//! `CHECKPOINT` after such an INSERT killed the server, and recovery from
//! the log brought the row back for the next checkpoint to fail on again.

#[path = "common/mod.rs"]
mod common;

use spg_embedded::Database;
use spg_storage::Value;

const SHAPE: &str = "SELECT cardinality(i)::text || ',' || i[70000]::text || ',' \
                     || cardinality(t)::text || ',' || t[69999] || ',' \
                     || (b[3] IS NULL)::text FROM big";

fn shape(db: &mut Database) -> String {
    match db.query(SHAPE).unwrap()[0][0].clone() {
        Value::Text(s) => s.to_string(),
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_long_array_survives_a_checkpoint() {
    let dir = std::env::temp_dir()
        .join("spg-tests")
        .join(format!("spg-long-array-{}", common::unique_nanos()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("d.spgdb");
    {
        let mut db = Database::open_path(&path).unwrap();
        for sql in [
            "CREATE TABLE big (i int[], t text[], b bigint[])",
            "INSERT INTO big SELECT array_agg(g), array_agg(g::text), \
             array_agg(CASE WHEN g = 3 THEN NULL ELSE g::bigint END) \
             FROM generate_series(1, 70000) g",
            "CHECKPOINT",
        ] {
            db.execute(sql).unwrap();
        }
        assert_eq!(shape(&mut db), "70000,70000,70000,69999,true");
    }
    let mut db = Database::open_path(&path).unwrap();
    assert_eq!(shape(&mut db), "70000,70000,70000,69999,true");
    db.execute("CHECKPOINT").unwrap();
}
