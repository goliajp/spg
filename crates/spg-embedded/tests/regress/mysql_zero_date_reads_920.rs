//! 9.2.0 — `Database::explain`, which runs through the engine's read-only
//! path, reads `'0000-00-00'` as the session's other statements do.

use spg_embedded::Database;

#[test]
fn explain_reads_a_zero_date_under_the_session_s_sql_mode() {
    let mut db = Database::open_in_memory();
    for sql in [
        "SET sql_mode = ''",
        "CREATE TABLE z (id int PRIMARY KEY, d date NOT NULL)",
        "INSERT INTO z VALUES (1, '0000-00-00'), (2, '2020-01-02')",
    ] {
        db.execute(sql).unwrap();
    }
    let read = "SELECT id FROM z WHERE d = '0000-00-00'";
    assert_eq!(db.query(read).unwrap().len(), 1);
    let plan = db.explain(read).unwrap().join("\n");
    assert!(plan.contains("z"), "{plan}");
    let plan = db.explain(&format!("ANALYZE {read}")).unwrap().join("\n");
    assert!(plan.contains("rows=1"), "{plan}");
    db.execute("SET sql_mode = DEFAULT").unwrap();
    let err = db.explain(&format!("ANALYZE {read}")).unwrap_err();
    assert!(err.to_string().contains("'0000-00-00'"), "{err}");
}
