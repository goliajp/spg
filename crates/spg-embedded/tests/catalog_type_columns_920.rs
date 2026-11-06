//! 9.2.0 — tid, cid, oidvector and int2vector are column types, as on
//! PostgreSQL 18.6; CREATE TABLE refused each, "type ... does not exist".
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
fn a_catalog_type_is_a_column_type() {
    let dir = std::env::temp_dir().join("spg-tests").join(format!(
        "spg-catalog-type-columns-{}",
        common::unique_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("d.spgdb");
    {
        let mut db = Database::open_path(&path).unwrap();
        for sql in [
            "CREATE TABLE vt (k int, t tid, c cid, o oidvector, i int2vector)",
            "INSERT INTO vt VALUES (1, '(0,1)', '5', '23 25', '1 2'), (2, '(3,4)', '7', '', '3')",
            "CHECKPOINT",
        ] {
            db.execute(sql).unwrap();
        }
    }
    let mut db = Database::open_path(&path).unwrap();
    for (sql, want) in [
        (
            "SELECT string_agg(concat_ws('/', t, c, o, i), ' ' ORDER BY k) FROM vt",
            "(0,1)/5/23 25/1 2 (3,4)/7//3",
        ),
        (
            "SELECT string_agg(k::text, ',' ORDER BY k) FROM vt WHERE t > '(1,0)'",
            "2",
        ),
        (
            "SELECT string_agg(o[0]::text || '-' || i[0], ',' ORDER BY k) FROM vt",
            "23-1",
        ),
        (
            "SELECT string_agg(attname || ' ' || atttypid || ' ' || format_type(atttypid, atttypmod), \
             ', ' ORDER BY attnum) FROM pg_attribute WHERE attrelid = 'vt'::regclass AND attnum > 1",
            "t 27 tid, c 29 cid, o 30 oidvector, i 22 int2vector",
        ),
        (
            "SELECT string_agg(udt_name, ', ' ORDER BY ordinal_position) \
             FROM information_schema.columns WHERE table_name = 'vt' AND ordinal_position > 1",
            "tid, cid, oidvector, int2vector",
        ),
    ] {
        assert_eq!(text(&mut db, sql), want, "{sql}");
    }
}
