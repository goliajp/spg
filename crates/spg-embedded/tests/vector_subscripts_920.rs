//! 9.2.0 — a catalog vector (`proargtypes`, `indkey`) is subscripted from
//! 0, as on PostgreSQL 18.6: array_lower, array_upper and array_dims count
//! from 0, an empty vector included, and a slice of one is an ordinary
//! array. SPG reported 1-based bounds and refused the slice. Expected
//! values are PostgreSQL 18.6's.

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
fn a_catalog_vector_counts_from_zero() {
    let dir = std::env::temp_dir()
        .join("spg-tests")
        .join(format!("spg-vector-subscripts-{}", common::unique_nanos()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut db = Database::open_path(dir.join("d.spgdb")).unwrap();
    db.execute("CREATE FUNCTION ov2(a int, b text) RETURNS int LANGUAGE sql AS 'SELECT 1'")
        .unwrap();
    for (sql, want) in [
        (
            "SELECT concat_ws('|', proargtypes[0], proargtypes[1], proargtypes[2] IS NULL, \
             array_lower(proargtypes, 1), array_upper(proargtypes, 1), \
             array_length(proargtypes, 1), array_dims(proargtypes), cardinality(proargtypes), \
             array_ndims(proargtypes)) FROM pg_proc WHERE proname = 'ov2'",
            "23|25|t|0|1|2|[0:1]|2|1",
        ),
        (
            "SELECT concat_ws('|', array_dims(proargtypes[0:1]), proargtypes[0:1]::text, \
             proargtypes[:0]::text, array_dims(proargtypes[5:9]) IS NULL, \
             proargtypes[5:9]::text) FROM pg_proc WHERE proname = 'ov2'",
            "[1:2]|{23,25}|{23}|t|{}",
        ),
        (
            "SELECT concat_ws('|', array_lower(''::oidvector, 1), array_dims(''::oidvector), \
             array_upper(''::int2vector, 1), ('1 2 3'::int2vector)[1:1]::text, \
             pg_typeof(('1 2 3'::int2vector)[1:1]))",
            "0|[0:-1]|-1|{2}|smallint[]",
        ),
    ] {
        assert_eq!(text(&mut db, sql), want, "{sql}");
    }
}
