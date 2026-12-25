//! 9.2.0 — a SELECT that writes through a function it calls, or draws from
//! a sequence, is there after a crash of the embedded engine: sent as text
//! or prepared with values, outside a block and in one.

use spg_embedded::{Database, Value};

const STATE: &str = "SELECT concat_ws('|', (SELECT string_agg(a::text, ',' ORDER BY a) FROM k), \
                     (SELECT last_value FROM s), (SELECT last_value FROM s2), \
                     (SELECT string_agg(v::text, ',' ORDER BY v) FROM t))";

fn state(db: &mut Database) -> String {
    spg_engine::eval::value_to_text(&db.query(STATE).unwrap()[0][0])
}

#[test]
fn a_select_that_writes_is_there_after_a_crash() {
    let dir = std::env::temp_dir().join("spg-tests").join(format!(
        "spg-writing-selects-{}",
        crate::common::unique_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let db_path = dir.join("spg.db");
    let wal = || -> usize {
        std::fs::read_dir(dir.join("spg.db.wal"))
            .unwrap()
            .map(|e| std::fs::read(e.unwrap().path()).unwrap())
            .map(|b| b.iter().rposition(|&x| x != 0).map_or(0, |i| i + 1))
            .sum()
    };
    let live = {
        let mut db = Database::open_path(&db_path).unwrap();
        for sql in [
            "CREATE TABLE t (v int)",
            "INSERT INTO t VALUES (10), (20)",
            "CREATE TABLE k (a int)",
            "CREATE SEQUENCE s",
            "CREATE SEQUENCE s2",
            "CREATE FUNCTION f(x int) RETURNS int LANGUAGE plpgsql \
             AS $$ BEGIN INSERT INTO k VALUES (x); RETURN x; END $$",
        ] {
            db.execute(sql).unwrap();
        }
        let bound = |db: &mut Database, sql: &str, value: i32| {
            let stmt = db.prepare(sql).unwrap();
            db.execute_prepared(&stmt, &[Value::Int(value)]).unwrap();
        };
        for (block, base) in [(false, 0), (true, 10)] {
            if block {
                db.execute("BEGIN").unwrap();
                db.execute("INSERT INTO k VALUES (100)").unwrap();
            }
            db.execute(&format!("SELECT f({})", base + 1)).unwrap();
            db.execute("SELECT nextval('s')").unwrap();
            bound(&mut db, "SELECT f($1::int)", base + 2);
            bound(&mut db, "SELECT setval('s2', $1::int)", base + 50);
            bound(
                &mut db,
                "WITH w AS (UPDATE t SET v = v + $1::int RETURNING v) SELECT v FROM w",
                1,
            );
            if block {
                db.execute("COMMIT").unwrap();
            }
        }
        let before = wal();
        assert!(before > 0, "the log is not where this test looks");
        db.execute("SELECT v FROM t").unwrap();
        bound(&mut db, "SELECT abs(v) FROM t WHERE v > $1::int", 1);
        assert_eq!(wal(), before, "a read was logged");
        let live = state(&mut db);
        db.simulate_crash();
        live
    };
    assert_eq!(live, "1,2,11,12,100|2|60|12,22");
    Database::force_unlock(&db_path).unwrap();
    assert_eq!(state(&mut Database::open_path(&db_path).unwrap()), live);
}

/// What the statement before it called says nothing about a prepared read:
/// directly after a call that writes it adds nothing to the log.
#[test]
fn a_prepared_read_after_a_writing_call_is_not_logged() {
    let dir = std::env::temp_dir().join("spg-tests").join(format!(
        "spg-read-after-call-{}",
        crate::common::unique_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    let wal = || -> Vec<u8> {
        std::fs::read_dir(dir.join("spg.db.wal"))
            .unwrap()
            .flat_map(|e| std::fs::read(e.unwrap().path()).unwrap())
            .collect()
    };
    let length = || wal().iter().filter(|&&x| x != 0).count();
    let mut db = Database::open_path(dir.join("spg.db")).unwrap();
    for sql in [
        "CREATE TABLE t (v int)",
        "INSERT INTO t VALUES (10)",
        "CREATE TABLE k (a int)",
        "CREATE FUNCTION f(x int) RETURNS int LANGUAGE plpgsql \
         AS $$ BEGIN INSERT INTO k VALUES (x); RETURN x; END $$",
    ] {
        db.execute(sql).unwrap();
    }
    let call = db.prepare("SELECT f($1::int)").unwrap();
    let read = db
        .prepare("SELECT abs(v) FROM t WHERE v > $1::int")
        .unwrap();
    let start = length();
    db.execute_prepared(&call, &[Value::Int(1)]).unwrap();
    let called = length();
    assert!(called > start, "the call was not logged");
    db.execute_prepared(&read, &[Value::Int(1)]).unwrap();
    assert_eq!(length(), called, "a read after a call was logged");
    // `query_prepared` logs nothing of its own
    db.query_prepared(&call, &[Value::Int(2)]).unwrap();
    db.execute_prepared(&read, &[Value::Int(1)]).unwrap();
    assert_eq!(length(), called, "a read after a queried call was logged");
    db.execute("BEGIN").unwrap();
    db.execute_prepared(&call, &[Value::Int(3)]).unwrap();
    db.execute_prepared(&read, &[Value::Int(1)]).unwrap();
    db.execute("COMMIT").unwrap();
    let log = wal();
    let logs = |text: &[u8]| log.windows(text.len()).any(|w| w == text);
    assert!(logs(b"f("), "the block's call was not logged");
    assert!(!logs(b"abs("), "a read in a block was logged");
}
