//! 9.2.0 — `pg_lsn` is a column type, as on PostgreSQL 18.6. A cast to it
//! worked, but CREATE TABLE refused it: "type \"pg_lsn\" does not exist".
//! Expected values are PostgreSQL 18.6's.

#[path = "common/mod.rs"]
mod common;

use spg_embedded::Database;
use spg_storage::Value;

fn text(db: &mut Database, sql: &str) -> String {
    match db.query(sql).unwrap()[0][0].clone() {
        Value::Text(s) => s.to_string(),
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_pg_lsn_column_holds_and_orders_its_values() {
    let dir = std::env::temp_dir()
        .join("spg-tests")
        .join(format!("spg-pg-lsn-{}", common::unique_nanos()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("d.spgdb");
    {
        let mut db = Database::open_path(&path).unwrap();
        for sql in [
            "CREATE TABLE lsn (k int, v pg_lsn)",
            "INSERT INTO lsn VALUES (1, '0/16B374D8'), (2, 'FF/1'), (3, NULL)",
            "CHECKPOINT",
        ] {
            db.execute(sql).unwrap();
        }
        assert!(db.execute("INSERT INTO lsn VALUES (4, 'nope')").is_err());
    }
    let mut db = Database::open_path(&path).unwrap();
    for (sql, want) in [
        (
            "SELECT string_agg(coalesce(v::text, '-'), ' ' ORDER BY v NULLS LAST) FROM lsn",
            "0/16B374D8 FF/1 -",
        ),
        (
            "SELECT string_agg(k::text, ',') FROM lsn WHERE v > '1/0'",
            "2",
        ),
        (
            "SELECT ((SELECT v FROM lsn WHERE k = 2) - (SELECT v FROM lsn WHERE k = 1))::text",
            "1094835800873",
        ),
        (
            "SELECT atttypid || ' ' || format_type(atttypid, atttypmod) FROM pg_attribute \
             WHERE attrelid = 'lsn'::regclass AND attname = 'v'",
            "3220 pg_lsn",
        ),
        (
            "SELECT data_type || ' ' || udt_name FROM information_schema.columns \
             WHERE table_name = 'lsn' AND column_name = 'v'",
            "pg_lsn pg_lsn",
        ),
    ] {
        assert_eq!(text(&mut db, sql), want, "{sql}");
    }
}
