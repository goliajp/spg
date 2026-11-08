//! 9.2.0 — a system catalog's oid reads as its name through regclass,
//! from a literal and from the `tableoid` of a catalog row alike:
//! `select tableoid::regclass from pg_publication` is `pg_publication`
//! in PostgreSQL 18.6, where 9.1.0 showed the number. Expected values
//! are PostgreSQL 18.6's.

use spg_embedded::Database;
use spg_storage::Value;

#[test]
fn a_catalog_oid_reads_as_its_name_through_regclass() {
    let mut db = Database::open_in_memory();
    db.execute("CREATE PUBLICATION pp FOR ALL TABLES").unwrap();
    let mut wrong = Vec::new();
    for (sql, want) in [
        (
            "SELECT 6104::regclass::text || ' ' || 1259::regclass::text || ' ' || 12068::regclass::text",
            "pg_publication pg_class pg_publication_tables",
        ),
        (
            "SELECT tableoid::regclass::text FROM pg_publication",
            "pg_publication",
        ),
        (
            "SELECT tableoid::regclass::text FROM pg_class LIMIT 1",
            "pg_class",
        ),
        ("SELECT 13000::regclass::text", "13000"),
    ] {
        let got = db.query(sql).unwrap()[0][0].clone();
        if got != Value::text(want) {
            wrong.push(format!("{sql}: {got:?}"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}
