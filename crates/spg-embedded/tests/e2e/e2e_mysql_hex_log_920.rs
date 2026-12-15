//! What a prepared write in a MySQL session is logged as: a hexadecimal
//! literal of more than eight bytes where a truth value is taken as it was
//! written, and none of the engine's own note of it.

use spg_embedded::{Database, QueryResult, Value};

fn all_bytes(dir: &std::path::Path) -> Vec<u8> {
    let mut out = Vec::new();
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            out.extend(all_bytes(&path));
        } else {
            out.extend(std::fs::read(&path).unwrap());
        }
    }
    out
}

fn rows(db: &mut Database) -> Vec<Value<'static>> {
    match db.execute("SELECT i FROM t ORDER BY i").unwrap() {
        QueryResult::Rows { rows, .. } => rows.into_iter().map(|r| r.values[0].clone()).collect(),
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_prepared_wide_literal_logs_as_written() {
    let dir = std::env::temp_dir().join("spg-tests").join(format!(
        "spg-embedded-hex-log-{}",
        crate::common::unique_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let mut db = Database::open_path(dir.join("d.db")).unwrap();
    db.set_checkpoint_threshold_bytes(u64::MAX);
    db.engine_mut().set_mysql_wire_session();
    db.execute("SET sql_mode = ''").unwrap();
    db.execute("CREATE TABLE t (i int)").unwrap();
    db.execute("INSERT INTO t VALUES (1), (2), (3)").unwrap();
    let update = "UPDATE t SET i = i + (NOT x'010203040506070809') WHERE i > $1";
    let update = db.prepare(update).unwrap();
    let set = db.prepare("SET @v = NOT x'010203040506070809'").unwrap();
    db.execute("BEGIN").unwrap();
    db.execute_prepared(&update, &[Value::Int(1)]).unwrap();
    db.execute_prepared(&set, &[]).unwrap();
    db.execute("COMMIT").unwrap();
    assert_eq!(rows(&mut db), [Value::Int(1), Value::Int(3), Value::Int(4)]);
    db.simulate_crash();
    let logged = all_bytes(&dir);
    assert!(
        logged
            .windows(16)
            .any(|w| w == b"010203040506070809"[..16].as_ref()),
        "the UPDATE is not in the log"
    );
    let noted = logged.windows(4).any(|w| w == b"hex:");
    assert!(!noted, "a literal's note reached the log");
    let _ = std::fs::remove_dir_all(&dir);
}
