//! 9.2.0 — `pg_partitioned_table.partclass` and `partcollation` name each
//! key column's default operator class (hash for HASH, btree otherwise) and
//! collation; SPG answered zeros, and pg_dump reads partclass to decide
//! whether to write a class. A varchar key or index column had no class
//! at all. Expected values are PostgreSQL 18.6's.

use spg_embedded::Database;
use spg_storage::Value;

#[test]
fn partition_keys_name_their_operator_classes_and_collations() {
    let mut db = Database::open_in_memory();
    for sql in [
        "CREATE TABLE zpr (a int, b text, c date) PARTITION BY RANGE (a)",
        "CREATE TABLE zpl (b text) PARTITION BY LIST (b)",
        "CREATE TABLE zph (a int, b text COLLATE \"C\") PARTITION BY HASH (a, b)",
        "CREATE TABLE zpd (d date, b bigint, s smallint, t timestamptz, ts timestamp) \
         PARTITION BY RANGE (d, b, s, t, ts)",
        "CREATE TABLE zpm (v varchar(5), w text) PARTITION BY HASH (v, w)",
    ] {
        db.execute(sql).unwrap_or_else(|e| panic!("{sql}: {e}"));
    }
    let rows = db
        .query(
            "SELECT string_agg(c.relname || '|' || p.partclass::text || '|' || p.partcollation::text, \
             '; ' ORDER BY c.relname) FROM pg_partitioned_table p \
             JOIN pg_class c ON c.oid = p.partrelid WHERE c.relname LIKE 'zp%'",
        )
        .unwrap();
    assert_eq!(
        rows[0][0],
        Value::text(
            "zpd|3122 3124 1979 3127 3128|0 0 0 0 0; zph|10020 10037|0 950; zpl|3126|100; \
             zpm|10037 10037|100 100; zpr|1978|0"
        )
    );
    // varchar, binary-coercible to text, takes text's classes in an index too
    db.execute("CREATE TABLE zv (v varchar(5))").unwrap();
    db.execute("CREATE INDEX zvi ON zv (v)").unwrap();
    db.execute("CREATE INDEX zvh ON zv USING hash (v)").unwrap();
    let rows = db
        .query(
            "SELECT string_agg(indexrelid::regclass::text || '|' || indclass::text, '; ' \
             ORDER BY indexrelid::regclass::text) FROM pg_index WHERE indrelid = 'zv'::regclass",
        )
        .unwrap();
    assert_eq!(rows[0][0], Value::text("zvh|10037; zvi|3126"));
}
