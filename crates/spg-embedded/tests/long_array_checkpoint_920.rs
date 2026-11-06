//! 9.2.0 — a row holding an array, a tsvector or a multirange of more
//! than 65535 elements survives a checkpoint and a reopen. Writing one into a snapshot panicked: on 9.1.0
//! `CHECKPOINT` after such an INSERT killed the server, and recovery from
//! the log brought the row back for the next checkpoint to fail on again.

#[path = "common/mod.rs"]
mod common;

use spg_embedded::Database;
use spg_storage::Value;

const SHAPE: &str = "SELECT cardinality(i)::text || ',' || i[70000]::text || ',' \
                     || cardinality(t)::text || ',' || t[69999] || ',' \
                     || (b[3] IS NULL)::text FROM big";

const OTHERS: &str = "SELECT length(v)::text || ',' || (v @@ 'w69999'::tsquery)::text \
                      || ',' || (m @> 139998)::text || ',' || (m @> 139999)::text FROM big2";

fn shape(db: &mut Database) -> String {
    text(db, SHAPE)
}

fn text(db: &mut Database, sql: &str) -> String {
    match db.query(sql).unwrap()[0][0].clone() {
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
            "CREATE TABLE big2 (v tsvector, m int4multirange)",
            "INSERT INTO big2 (v) SELECT to_tsvector('simple', string_agg('w' || g, ' ')) \
             FROM generate_series(1, 70000) g",
        ] {
            db.execute(sql).unwrap();
        }
        let ranges: Vec<String> = (1..=70_000)
            .map(|g| format!("[{},{})", 2 * g, 2 * g + 1))
            .collect();
        db.execute(&format!("UPDATE big2 SET m = '{{{}}}'", ranges.join(",")))
            .unwrap();
        db.execute("CHECKPOINT").unwrap();
        assert_eq!(shape(&mut db), "70000,70000,70000,69999,true");
        assert_eq!(text(&mut db, OTHERS), "70000,true,true,false");
    }
    let mut db = Database::open_path(&path).unwrap();
    assert_eq!(shape(&mut db), "70000,70000,70000,69999,true");
    assert_eq!(text(&mut db, OTHERS), "70000,true,true,false");
    db.execute("CHECKPOINT").unwrap();
}
