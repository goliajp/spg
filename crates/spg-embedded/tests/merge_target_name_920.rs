//! 9.2.0 — a MERGE target written without an alias is named in its clauses
//! by its table's own name, as PostgreSQL 18.6 names it: `MERGE INTO sa.x
//! … ON x.k = v.k`, and any MERGE in a database made by CREATE DATABASE.
//! The alias defaulted to the target's catalog key (`sa\0x`,
//! `x1\0public\0x`), so `x.k` was "missing FROM-clause entry for table x".

use spg_embedded::Database;
use spg_storage::Value;

#[test]
fn a_merge_target_is_named_by_its_table() {
    let mut db = Database::open_in_memory();
    db.execute("CREATE DATABASE x1").unwrap();
    for (database, table) in [("postgres", "sa.x"), ("x1", "x"), ("x1", "sa.x")] {
        db.execute(&format!("SET spg.database = '{database}'"))
            .unwrap();
        db.execute("CREATE SCHEMA IF NOT EXISTS sa").unwrap();
        db.execute(&format!("DROP TABLE IF EXISTS {table}"))
            .unwrap();
        db.execute(&format!("CREATE TABLE {table} (k int PRIMARY KEY, n int)"))
            .unwrap();
        db.execute(&format!("INSERT INTO {table} VALUES (1, 1), (2, 0)"))
            .unwrap();
        db.execute(&format!(
            "MERGE INTO {table} USING (VALUES (2, 10)) v(k, n) ON x.k = v.k \
             WHEN MATCHED THEN UPDATE SET n = v.n"
        ))
        .unwrap();
        let got = db
            .query(&format!(
                "SELECT string_agg(k || '|' || n, ',' ORDER BY k) FROM {table}"
            ))
            .unwrap();
        assert_eq!(got[0][0], Value::text("1|1,2|10"), "{database} {table}");
    }
    // a view as the target, named by the view's own name
    db.execute("SET spg.database = 'x1'").unwrap();
    db.execute("CREATE TABLE y (k int PRIMARY KEY, n int)")
        .unwrap();
    db.execute("INSERT INTO y VALUES (1, 1), (2, 0)").unwrap();
    db.execute("CREATE VIEW vy AS SELECT * FROM y").unwrap();
    db.execute(
        "MERGE INTO vy USING (VALUES (2, 10)) v(k, n) ON vy.k = v.k WHEN MATCHED THEN UPDATE SET n = v.n",
    )
    .unwrap();
    let got = db
        .query("SELECT string_agg(k || '|' || n, ',' ORDER BY k) FROM y")
        .unwrap();
    assert_eq!(got[0][0], Value::text("1|1,2|10"));
}
