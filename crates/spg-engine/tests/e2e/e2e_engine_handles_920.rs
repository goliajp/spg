//! 9.2.0 — one engine handle per connection over one committed database.
//!
//! The server gives each connection a handle ([`Engine::connect`]) after the
//! root engine has put its committed database where every handle reaches it
//! ([`Engine::detach_world`]). A handle runs a statement inside a section:
//! `enter_write` holds the committed database alone, `enter_read` shares it.
//! These pin what one handle must see of another's work, and that the
//! sections exclude each other as they claim to.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Barrier};
use std::time::Duration;

use spg_engine::{Engine, EngineError, QueryResult, TxId};

fn root() -> Engine {
    let mut e = Engine::new();
    e.detach_world();
    e
}

/// An autocommit read, as the server runs one: shared, and through the
/// read-only entry (the statement entry proper counts a finished
/// autocommit statement against the committed database).
fn cells(e: &mut Engine, sql: &str) -> String {
    let s = e.enter_read();
    match s
        .execute_readonly(sql)
        .unwrap_or_else(|x| panic!("{sql}: {x:?}"))
    {
        QueryResult::Rows { rows, .. } => rows
            .iter()
            .map(|r| {
                r.values
                    .iter()
                    .map(spg_engine::eval::value_to_text)
                    .collect::<Vec<_>>()
                    .join(":")
            })
            .collect::<Vec<_>>()
            .join(","),
        other => panic!("{sql}: {other:?}"),
    }
}

fn write(e: &mut Engine, sql: &str) {
    e.enter_write()
        .execute(sql)
        .unwrap_or_else(|x| panic!("{sql}: {x:?}"));
}

fn write_in(e: &mut Engine, tx: TxId, sql: &str) -> Result<QueryResult, EngineError> {
    e.enter_write().execute_in(sql, tx)
}

#[test]
fn a_handle_reads_what_another_committed() {
    let mut r = root();
    let mut a = r.connect();
    let mut b = r.connect();
    write(&mut a, "CREATE TABLE t (id int PRIMARY KEY, v text)");
    write(&mut a, "INSERT INTO t VALUES (1, 'one')");
    assert_eq!(cells(&mut b, "SELECT id, v FROM t"), "1:one");
}

#[test]
fn a_transaction_is_invisible_to_other_handles_until_it_commits() {
    let mut r = root();
    let mut a = r.connect();
    let mut b = r.connect();
    write(&mut a, "CREATE TABLE t (id int PRIMARY KEY)");
    let tx = a.alloc_tx_id();
    write_in(&mut a, tx, "BEGIN").unwrap();
    write_in(&mut a, tx, "INSERT INTO t VALUES (7)").unwrap();
    assert_eq!(cells(&mut b, "SELECT count(*) FROM t"), "0");
    assert!(
        b.in_transaction(),
        "another handle's open transaction is seen"
    );
    write_in(&mut a, tx, "COMMIT").unwrap();
    assert_eq!(cells(&mut b, "SELECT id FROM t"), "7");
    assert!(!b.in_transaction());
}

#[test]
fn a_key_one_handle_holds_uncommitted_makes_another_wait() {
    let mut r = root();
    let mut a = r.connect();
    let mut b = r.connect();
    write(&mut a, "CREATE TABLE t (k int UNIQUE)");
    let tx = a.alloc_tx_id();
    write_in(&mut a, tx, "BEGIN").unwrap();
    write_in(&mut a, tx, "INSERT INTO t VALUES (1)").unwrap();
    let got = b.enter_write().execute("INSERT INTO t VALUES (1)");
    assert!(
        matches!(got, Err(EngineError::LockWouldBlock)),
        "the second writer of the key waits for the first, got {got:?}"
    );
    write_in(&mut a, tx, "ROLLBACK").unwrap();
    write(&mut b, "INSERT INTO t VALUES (1)");
}

#[test]
fn settings_are_the_connections_own() {
    let mut r = root();
    let mut a = r.connect();
    let mut b = r.connect();
    write(&mut a, "CREATE SCHEMA s1");
    write(&mut a, "SET search_path = s1");
    write(&mut a, "CREATE TABLE t (id int)");
    write(&mut b, "CREATE TABLE t (id int)");
    assert_eq!(
        cells(
            &mut a,
            "SELECT table_schema FROM information_schema.tables WHERE table_name = 't' ORDER BY 1"
        ),
        "public,s1"
    );
    assert_eq!(cells(&mut b, "SELECT current_schema()"), "public");
}

#[test]
fn a_notification_reaches_the_listening_handle() {
    let mut r = root();
    let mut a = r.connect();
    let mut b = r.connect();
    b.set_current_session(2);
    write(&mut b, "LISTEN ch");
    a.set_current_session(1);
    write(&mut a, "NOTIFY ch, 'hi'");
    let got = a.enter_write().take_routed_notifications();
    assert_eq!(got.len(), 1, "{got:?}");
    assert_eq!(got[0].listeners, vec![2]);
    assert_eq!(got[0].sender, 1);
}

/// Another connection's DDL evicts the plans cached for the table it
/// changed (`e2e_plan_cache_invalidation` pins the same inside one
/// engine). This handle's sessions cannot be reached from there: they
/// learn it from the shared plan epoch and clear before the next lookup.
#[test]
fn another_handles_ddl_clears_this_handles_cached_plans() {
    let mut r = root();
    let mut a = r.connect();
    let mut b = r.connect();
    write(&mut a, "CREATE TABLE users (id int, name text)");
    write(&mut a, "CREATE TABLE orders (id int)");
    {
        let mut s = b.enter_write();
        s.prepare_cached("SELECT * FROM users WHERE id = 1")
            .unwrap();
        s.prepare_cached("SELECT * FROM orders WHERE id = 10")
            .unwrap();
        assert_eq!(s.plan_cache().len(), 2);
    }
    write(&mut a, "CREATE INDEX users_id ON users (id)");
    let mut s = b.enter_write();
    s.prepare_cached("SELECT * FROM orders WHERE id = 10")
        .unwrap();
    assert_eq!(
        s.plan_cache().len(),
        1,
        "the plans cached before another handle's DDL are gone"
    );
}

/// A write inside a read section would land in nobody's copy and vanish:
/// it is refused as an internal error, and the committed database keeps
/// what it had.
#[test]
fn a_write_inside_a_read_section_is_an_error_not_a_lost_write() {
    let mut r = root();
    let mut a = r.connect();
    write(&mut a, "CREATE TABLE t (id int)");
    let got = a.enter_read().execute("INSERT INTO t VALUES (1)");
    assert!(
        matches!(got, Err(EngineError::Internal(_))),
        "a write in a read section is refused, got {got:?}"
    );
    assert_eq!(cells(&mut a, "SELECT count(*) FROM t"), "0");
}

#[test]
fn a_writer_waits_for_the_readers_and_readers_share() {
    let mut r = root();
    let mut a = r.connect();
    let mut b = r.connect();
    write(&mut a, "CREATE TABLE t (id int)");
    let mut c = r.connect();
    let reading_a = a.enter_read();
    // A second reader enters while the first is inside.
    drop(b.enter_read());
    let entered = Arc::new(AtomicBool::new(false));
    let at_the_door = Arc::new(Barrier::new(2));
    let writer = {
        let entered = entered.clone();
        let at_the_door = at_the_door.clone();
        std::thread::spawn(move || {
            at_the_door.wait();
            let _w = c.enter_write();
            entered.store(true, Ordering::SeqCst);
        })
    };
    at_the_door.wait();
    std::thread::sleep(Duration::from_millis(100));
    assert!(
        !entered.load(Ordering::SeqCst),
        "the writer entered while a reader was inside"
    );
    drop(reading_a);
    writer.join().unwrap();
    assert!(entered.load(Ordering::SeqCst));
}

fn read_in(e: &mut Engine, tx: TxId, sql: &str) -> Result<QueryResult, EngineError> {
    e.enter_read().execute_in(sql, tx)
}

/// A statement of an open transaction that writes only the transaction's
/// own catalog runs in a read section, next to other readers.
#[test]
fn a_transactions_insert_runs_in_a_read_section() {
    let mut r = root();
    let mut a = r.connect();
    write(&mut a, "CREATE TABLE t (id int PRIMARY KEY, v text)");
    let tx = a.alloc_tx_id();
    write_in(&mut a, tx, "BEGIN").unwrap();
    read_in(&mut a, tx, "INSERT INTO t VALUES (1, 'one')").unwrap();
    read_in(&mut a, tx, "UPDATE t SET v = 'uno' WHERE id = 1").unwrap();
    let rows = read_in(&mut a, tx, "SELECT v FROM t").unwrap();
    assert!(matches!(rows, QueryResult::Rows { ref rows, .. } if rows.len() == 1));
    write_in(&mut a, tx, "COMMIT").unwrap();
    assert_eq!(cells(&mut a, "SELECT id, v FROM t"), "1:uno");
}

/// What writes the committed database — a sequence, a trigger, a function
/// that may, transaction control — is sent back from a read section before
/// it does anything, without aborting the transaction; a write section
/// then runs it as before.
#[test]
fn a_statement_that_writes_the_committed_database_is_sent_to_a_write_section() {
    let mut r = root();
    let mut a = r.connect();
    write(&mut a, "CREATE TABLE s (id serial PRIMARY KEY, v int)");
    write(&mut a, "CREATE SEQUENCE q");
    write(&mut a, "CREATE TABLE audit (n int)");
    write(&mut a, "CREATE TABLE trig (n int)");
    write(
        &mut a,
        "CREATE FUNCTION log_it() RETURNS trigger LANGUAGE plpgsql AS \
         $$ BEGIN INSERT INTO audit VALUES (NEW.n); RETURN NEW; END $$",
    );
    write(
        &mut a,
        "CREATE TRIGGER tg AFTER INSERT ON trig FOR EACH ROW EXECUTE FUNCTION log_it()",
    );
    let tx = a.alloc_tx_id();
    write_in(&mut a, tx, "BEGIN").unwrap();
    for sql in [
        "INSERT INTO s (v) VALUES (1)",
        "SELECT nextval('q')",
        "INSERT INTO trig VALUES (5)",
        "COMMIT",
    ] {
        let got = read_in(&mut a, tx, sql);
        assert!(
            matches!(got, Err(EngineError::NeedsWriteSection)),
            "{sql}: sent to a write section, got {got:?}"
        );
    }
    // Nothing happened and the transaction is still usable.
    write_in(&mut a, tx, "INSERT INTO s (v) VALUES (1)").unwrap();
    write_in(&mut a, tx, "SELECT nextval('q')").unwrap();
    write_in(&mut a, tx, "INSERT INTO trig VALUES (5)").unwrap();
    write_in(&mut a, tx, "COMMIT").unwrap();
    assert_eq!(cells(&mut a, "SELECT id, v FROM s"), "1:1");
    assert_eq!(cells(&mut a, "SELECT n FROM audit"), "5");
    assert_eq!(cells(&mut a, "SELECT last_value FROM q"), "1");
}

/// Two connections' transactions insert at the same time, each in a read
/// section on its own thread; both commit and every row is there.
#[test]
fn two_transactions_insert_side_by_side() {
    let mut r = root();
    let mut setup = r.connect();
    write(&mut setup, "CREATE TABLE t (who int, n int)");
    let go = Arc::new(Barrier::new(2));
    let workers: Vec<_> = (1..=2)
        .map(|who| {
            let mut h = r.connect();
            let go = go.clone();
            std::thread::spawn(move || {
                let tx = h.alloc_tx_id();
                h.enter_write().execute_in("BEGIN", tx).unwrap();
                go.wait();
                for n in 0..200 {
                    h.enter_read()
                        .execute_in(&format!("INSERT INTO t VALUES ({who}, {n})"), tx)
                        .unwrap();
                }
                h.enter_write().execute_in("COMMIT", tx).unwrap();
            })
        })
        .collect();
    for w in workers {
        w.join().unwrap();
    }
    assert_eq!(
        cells(
            &mut setup,
            "SELECT who, count(*) FROM t GROUP BY who ORDER BY who"
        ),
        "1:200,2:200"
    );
}
