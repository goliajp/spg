//! UPDATE ... FROM + DELETE ... USING — PG's joined DML, lowered
//! onto the correlated-subquery machinery.

use spg_engine::{Engine, QueryResult};

fn rows(e: &mut Engine, sql: &str) -> Vec<Vec<spg_storage::Value<'static>>> {
    let r = e
        .execute(sql)
        .unwrap_or_else(|err| panic!("{sql}: {err:?}"));
    let QueryResult::Rows { rows, .. } = r else {
        panic!("expected Rows");
    };
    rows.iter().map(|row| row.values.clone()).collect()
}

fn as_i64(v: &spg_storage::Value<'_>) -> i64 {
    match v {
        spg_storage::Value::Int(n) => i64::from(*n),
        spg_storage::Value::BigInt(n) => *n,
        other => panic!("expected integer, got {other:?}"),
    }
}

#[test]
fn update_from_joins_source_values() {
    let mut e = Engine::new();
    e.execute("CREATE TABLE tgt (id INT PRIMARY KEY, v INT)")
        .unwrap();
    e.execute("CREATE TABLE src (id INT, w INT)").unwrap();
    e.execute("INSERT INTO tgt VALUES (1, 10), (2, 20), (3, 30)")
        .unwrap();
    e.execute("INSERT INTO src VALUES (1, 100), (3, 300)")
        .unwrap();
    // Matched rows take the source value; unmatched stay.
    e.execute("UPDATE tgt SET v = src.w FROM src WHERE tgt.id = src.id")
        .unwrap();
    let got = rows(&mut e, "SELECT v FROM tgt ORDER BY id");
    assert_eq!(as_i64(&got[0][0]), 100);
    assert_eq!(as_i64(&got[1][0]), 20);
    assert_eq!(as_i64(&got[2][0]), 300);
}

#[test]
fn update_from_with_alias_and_mixed_assignment() {
    let mut e = Engine::new();
    e.execute("CREATE TABLE t2 (id INT PRIMARY KEY, v INT, n INT)")
        .unwrap();
    e.execute("CREATE TABLE s2 (id INT, w INT)").unwrap();
    e.execute("INSERT INTO t2 VALUES (1, 10, 0)").unwrap();
    e.execute("INSERT INTO s2 VALUES (1, 7)").unwrap();
    // One assignment reads the source, one only the target —
    // only the former wraps into a subquery.
    e.execute("UPDATE t2 SET v = s.w * 2, n = 5 FROM s2 AS s WHERE t2.id = s.id")
        .unwrap();
    let got = rows(&mut e, "SELECT v, n FROM t2");
    assert_eq!(as_i64(&got[0][0]), 14);
    assert_eq!(as_i64(&got[0][1]), 5);
}

#[test]
fn delete_using_removes_matches_only() {
    let mut e = Engine::new();
    e.execute("CREATE TABLE dt (id INT PRIMARY KEY)").unwrap();
    e.execute("CREATE TABLE kill (id INT)").unwrap();
    e.execute("INSERT INTO dt VALUES (1), (2), (3)").unwrap();
    e.execute("INSERT INTO kill VALUES (1), (3)").unwrap();
    e.execute("DELETE FROM dt USING kill WHERE dt.id = kill.id")
        .unwrap();
    let got = rows(&mut e, "SELECT id FROM dt");
    assert_eq!(got.len(), 1);
    assert_eq!(as_i64(&got[0][0]), 2);
}

fn setup_delete_with_trigger(deleting: &mut Engine) {
    use crate::e2e_engine_handles_920::write;

    write(
        deleting,
        "CREATE TABLE jobs (id int PRIMARY KEY, value int)",
    );
    write(deleting, "INSERT INTO jobs VALUES (1, 10), (2, 20)");
    for table in ["source_a", "source_b", "source_c"] {
        write(
            deleting,
            &format!("CREATE TABLE {table} (id int PRIMARY KEY)"),
        );
        write(deleting, &format!("INSERT INTO {table} VALUES (1)"));
    }
    write(deleting, "CREATE TABLE deleted_jobs (id int)");
    write(
        deleting,
        "CREATE FUNCTION record_delete() RETURNS trigger LANGUAGE plpgsql AS $$
         BEGIN INSERT INTO deleted_jobs VALUES (OLD.id); RETURN OLD; END $$",
    );
    write(
        deleting,
        "CREATE TRIGGER record_delete AFTER DELETE ON jobs FOR EACH ROW
         EXECUTE FUNCTION record_delete()",
    );
}

#[test]
fn joined_delete_rollback_restores_the_row_and_releases_its_lock() {
    use crate::e2e_engine_handles_920::{cells, root, write_in};

    let mut engine = root();
    let mut deleting = engine.connect();
    let mut updating = engine.connect();
    setup_delete_with_trigger(&mut deleting);

    let tx = deleting.alloc_tx_id();
    write_in(&mut deleting, tx, "BEGIN").unwrap();
    let sql = "DELETE FROM jobs j USING source_a a JOIN source_b b ON b.id = a.id
               JOIN source_c c ON c.id = a.id WHERE j.id = a.id RETURNING j.id";
    let QueryResult::Rows { rows: deleted, .. } = write_in(&mut deleting, tx, sql).unwrap() else {
        panic!("expected the deleted row");
    };
    assert_eq!(deleted.len(), 1);
    assert_eq!(as_i64(&deleted[0].values[0]), 1);
    let audit = write_in(&mut deleting, tx, "SELECT id FROM deleted_jobs").unwrap();
    let QueryResult::Rows { rows: audit, .. } = audit else {
        panic!("expected the trigger's audit row");
    };
    assert_eq!(audit.len(), 1);
    assert_eq!(as_i64(&audit[0].values[0]), 1);
    assert_eq!(
        rows(
            &mut updating.enter_write(),
            "SELECT id FROM jobs ORDER BY id FOR UPDATE SKIP LOCKED"
        ),
        vec![vec![spg_storage::Value::Int(2)]]
    );
    write_in(&mut deleting, tx, "ROLLBACK").unwrap();

    let changed = rows(
        &mut updating.enter_write(),
        "UPDATE jobs SET value = value + 1 WHERE id = 1 RETURNING value",
    );
    assert_eq!(changed, vec![vec![spg_storage::Value::Int(11)]]);
    assert_eq!(
        cells(&mut updating, "SELECT count(*) FROM deleted_jobs"),
        "0"
    );
}
