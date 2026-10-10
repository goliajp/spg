//! 9.2.0 — a MySQL derived table's columns carry MySQL's names, so the
//! check that refuses an unknown one before any row (PostgreSQL's rule)
//! does not refuse it in a MySQL session: `count(*)` is
//! `count(*)` there, not `count`.

use spg_engine::{Engine, QueryResult};

#[test]
fn a_mysql_derived_column_keeps_its_mysql_name() {
    let mut e = Engine::new();
    e.set_mysql_dialect(true);
    e.execute("CREATE TABLE t (id INT)").unwrap();
    e.execute("INSERT INTO t VALUES (1), (2)").unwrap();
    let QueryResult::Rows { rows, .. } = e
        .execute("SELECT x.`count(*)` FROM (SELECT count(*) FROM t) x")
        .unwrap()
    else {
        panic!("expected rows");
    };
    assert_eq!(rows.len(), 1);
    assert!(
        matches!(
            rows[0].values[0],
            spg_storage::Value::BigInt(2) | spg_storage::Value::Int(2)
        ),
        "{:?}",
        rows[0].values
    );
}
