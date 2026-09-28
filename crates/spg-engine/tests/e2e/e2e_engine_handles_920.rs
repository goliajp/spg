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

pub(crate) fn root() -> Engine {
    let mut e = Engine::new();
    e.detach_world();
    e
}

/// An autocommit read, as the server runs one: shared, and through the
/// read-only entry (the statement entry proper counts a finished
/// autocommit statement against the committed database).
pub(crate) fn cells(e: &mut Engine, sql: &str) -> String {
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

pub(crate) fn write(e: &mut Engine, sql: &str) {
    e.enter_write()
        .execute(sql)
        .unwrap_or_else(|x| panic!("{sql}: {x:?}"));
}

pub(crate) fn write_in(e: &mut Engine, tx: TxId, sql: &str) -> Result<QueryResult, EngineError> {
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
/// it is sent back before it does anything (and a write the check missed
/// would stop at the shared database's `DerefMut` as an internal error),
/// and the committed database keeps what it had.
#[test]
fn a_write_inside_a_read_section_is_sent_back_not_lost() {
    let mut r = root();
    let mut a = r.connect();
    write(&mut a, "CREATE TABLE t (id int)");
    let got = a.enter_read().execute("INSERT INTO t VALUES (1)");
    assert!(
        matches!(got, Err(EngineError::NeedsWriteSection)),
        "a write in a read section is sent back, got {got:?}"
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

/// A parent table whose children cascade on delete: inserting or updating
/// it fires no action and runs in a read section; deleting from it
/// reaches the children and is sent to a write section. (sentori's
/// `issues` is such a parent; every UPDATE of it was serialized.)
#[test]
fn only_the_statement_that_fires_a_cascade_is_sent_to_a_write_section() {
    let mut r = root();
    let mut a = r.connect();
    write(&mut a, "CREATE TABLE p (id int PRIMARY KEY, v int)");
    write(
        &mut a,
        "CREATE TABLE c (pid int REFERENCES p (id) ON DELETE CASCADE, n int)",
    );
    write(&mut a, "INSERT INTO p VALUES (1, 0)");
    write(&mut a, "INSERT INTO c VALUES (1, 1)");
    let tx = a.alloc_tx_id();
    write_in(&mut a, tx, "BEGIN").unwrap();
    for sql in [
        "INSERT INTO p VALUES (2, 0)",
        "UPDATE p SET v = v + 1 WHERE id = 1",
        "INSERT INTO p VALUES (1, 0) ON CONFLICT (id) DO UPDATE SET v = p.v + 1",
        "INSERT INTO c VALUES (2, 2)",
        "DELETE FROM c WHERE pid = 2",
    ] {
        read_in(&mut a, tx, sql).unwrap_or_else(|e| panic!("{sql}: {e:?}"));
    }
    let got = read_in(&mut a, tx, "DELETE FROM p WHERE id = 1");
    assert!(
        matches!(got, Err(EngineError::NeedsWriteSection)),
        "a cascading delete is sent to a write section, got {got:?}"
    );
    write_in(&mut a, tx, "DELETE FROM p WHERE id = 1").unwrap();
    write_in(&mut a, tx, "COMMIT").unwrap();
    assert_eq!(cells(&mut a, "SELECT id, v FROM p"), "2:0");
    assert_eq!(cells(&mut a, "SELECT count(*) FROM c"), "0");
}

fn dead_rows(e: &mut Engine, t: &str) -> String {
    cells(
        e,
        &format!("SELECT n_dead_tup FROM pg_stat_user_tables WHERE relname = '{t}'"),
    )
}

fn vacuum_tick(e: &mut Engine) -> usize {
    e.enter_write().autovacuum_tick()
}

/// 1500 rows of which the first 1200 were deleted and committed: over
/// the autovacuum threshold.
fn over_threshold(a: &mut Engine) {
    a.set_autovacuum_inline(false);
    write(a, "CREATE TABLE t (id int PRIMARY KEY, v int)");
    write(
        a,
        "INSERT INTO t SELECT g, 0 FROM generate_series(1, 1500) g",
    );
    write(a, "DELETE FROM t WHERE id <= 1200");
}

/// Another connection's open transaction does not stop autovacuum: the
/// rows deleted before it began are dead to it too. (It used to: every
/// open transaction anywhere stopped the worker, and a steady
/// transactional load never let it run.) The transaction goes on
/// writing and commits onto the vacuumed tables.
#[test]
fn autovacuum_runs_beside_another_connections_transaction() {
    let mut r = root();
    let mut a = r.connect();
    let mut worker = r.connect();
    over_threshold(&mut a);
    let tx = a.alloc_tx_id();
    write_in(&mut a, tx, "BEGIN").unwrap();
    write_in(&mut a, tx, "UPDATE t SET v = 1 WHERE id = 1300").unwrap();
    assert_eq!(vacuum_tick(&mut worker), 1);
    assert_eq!(dead_rows(&mut worker, "t"), "0");
    write_in(&mut a, tx, "UPDATE t SET v = v + 1 WHERE id = 1300").unwrap();
    write_in(&mut a, tx, "DELETE FROM t WHERE id = 1400").unwrap();
    write_in(&mut a, tx, "COMMIT").unwrap();
    assert_eq!(
        cells(&mut worker, "SELECT count(*), sum(v) FROM t"),
        "299:2"
    );
    assert_eq!(cells(&mut worker, "SELECT v FROM t WHERE id = 1300"), "2");
    assert_eq!(
        dead_rows(&mut worker, "t"),
        "3",
        "the transaction's two old versions and one delete, not the reclaimed 1200"
    );
}

/// A REPEATABLE READ snapshot taken before the deletes still sees the
/// deleted rows, so autovacuum leaves them until it ends. What the
/// snapshot reads is its own frozen copy either way; the rows stay in
/// the committed database through `vacuum_oldest_active`, whose writer
/// term (the transaction's version, taken at BEGIN) and snapshot term
/// each keep them — the count bites only with both ablated.
#[test]
fn autovacuum_keeps_what_a_held_snapshot_still_sees() {
    let mut r = root();
    let mut a = r.connect();
    let mut b = r.connect();
    let mut worker = r.connect();
    b.set_autovacuum_inline(false);
    write(&mut b, "CREATE TABLE t (id int PRIMARY KEY, v int)");
    write(
        &mut b,
        "INSERT INTO t SELECT g, 0 FROM generate_series(1, 1500) g",
    );
    let tx = a.alloc_tx_id();
    write_in(&mut a, tx, "BEGIN ISOLATION LEVEL REPEATABLE READ").unwrap();
    let seen = |a: &mut Engine| match read_in(a, tx, "SELECT count(*) FROM t").unwrap() {
        QueryResult::Rows { rows, .. } => spg_engine::eval::value_to_text(&rows[0].values[0]),
        other => panic!("{other:?}"),
    };
    assert_eq!(seen(&mut a), "1500");
    write(&mut b, "DELETE FROM t WHERE id <= 1200");
    vacuum_tick(&mut worker);
    assert_eq!(seen(&mut a), "1500", "the snapshot still sees every row");
    assert_eq!(
        dead_rows(&mut worker, "t"),
        "1200",
        "nothing it can see was reclaimed"
    );
    write_in(&mut a, tx, "COMMIT").unwrap();
    assert_eq!(vacuum_tick(&mut worker), 1);
    assert_eq!(dead_rows(&mut worker, "t"), "0");
    assert_eq!(cells(&mut worker, "SELECT count(*) FROM t"), "300");
}

fn read_auto(e: &mut Engine, sql: &str) -> Result<QueryResult, EngineError> {
    e.enter_read().execute(sql)
}

/// Outside a transaction a statement that only reads the committed
/// database — a SELECT, SHOW, a SET of the session's own settings — runs
/// next to other connections' statements; one that writes it (a DML
/// statement commits as it ends; `nextval`; a user function) is sent to a
/// write section with no effect. BEGIN starts a transaction in a read
/// section; ROLLBACK is sent to a write one (it carries counters into the
/// committed catalog).
#[test]
fn outside_a_transaction_only_what_reads_runs_in_a_read_section() {
    let mut r = root();
    let mut a = r.connect();
    write(&mut a, "CREATE TABLE t (id int)");
    write(&mut a, "CREATE SEQUENCE q");
    write(
        &mut a,
        "CREATE FUNCTION put(n int) RETURNS int LANGUAGE plpgsql AS \
         $$ BEGIN INSERT INTO t VALUES (n); RETURN n; END $$",
    );
    for sql in [
        "SELECT count(*) FROM t",
        "SET search_path = public",
        "SHOW search_path",
        "RESET search_path",
    ] {
        read_auto(&mut a, sql).unwrap_or_else(|e| panic!("{sql}: {e:?}"));
    }
    for sql in [
        "INSERT INTO t VALUES (1)",
        "SELECT nextval('q')",
        "SELECT put(7)",
        "EXPLAIN ANALYZE SELECT 1",
        "SELECT id FROM t FOR UPDATE",
        "SELECT * FROM (SELECT id FROM t FOR SHARE) s",
    ] {
        let got = read_auto(&mut a, sql);
        assert!(
            matches!(got, Err(EngineError::NeedsWriteSection)),
            "{sql}: sent to a write section, got {got:?}"
        );
    }
    assert_eq!(cells(&mut a, "SELECT count(*) FROM t"), "0", "nothing ran");
    assert_eq!(cells(&mut a, "SELECT last_value FROM q"), "1");

    let tx = a.alloc_tx_id();
    read_in(&mut a, tx, "BEGIN").unwrap();
    for sql in [
        "INSERT INTO t VALUES (1)",
        "SAVEPOINT s",
        "INSERT INTO t VALUES (2)",
        "ROLLBACK TO SAVEPOINT s",
        "RELEASE SAVEPOINT s",
    ] {
        read_in(&mut a, tx, sql).unwrap_or_else(|e| panic!("{sql}: {e:?}"));
    }
    let got = read_in(&mut a, tx, "ROLLBACK");
    assert!(
        matches!(got, Err(EngineError::NeedsWriteSection)),
        "{got:?}"
    );
    write_in(&mut a, tx, "COMMIT").unwrap();
    assert_eq!(cells(&mut a, "SELECT id FROM t"), "1");
}

/// The writer versions are every connection's: one handle's open
/// transaction is in progress for another, and its rollback is aborted.
#[test]
fn a_transaction_status_is_seen_from_another_handle() {
    let mut r = root();
    let mut a = r.connect();
    let mut b = r.connect();
    write(&mut a, "CREATE TABLE t (id int)");
    let tx = a.alloc_tx_id();
    read_in(&mut a, tx, "BEGIN").unwrap();
    let QueryResult::Rows { rows, .. } = read_in(&mut a, tx, "SELECT txid_current()").unwrap()
    else {
        panic!()
    };
    let xid = spg_engine::eval::value_to_text(&rows[0].values[0]);
    let status = |b: &mut Engine| cells(b, &format!("SELECT txid_status({xid})"));
    assert_eq!(status(&mut b), "in progress");
    write_in(&mut a, tx, "ROLLBACK").unwrap();
    assert_eq!(status(&mut b), "aborted");
}

/// What THIS connection is doing decides, not whether any connection has
/// a transaction open: a bare COMMIT still warns and succeeds (it used to
/// fail with "no active transaction"), and an autocommit statement still
/// counts as a committed transaction in `pg_stat_database`.
#[test]
fn another_connections_transaction_changes_nothing_here() {
    let mut r = root();
    let mut a = r.connect();
    let mut b = r.connect();
    write(&mut a, "CREATE TABLE t (id int)");
    let tx = b.alloc_tx_id();
    write_in(&mut b, tx, "BEGIN").unwrap();
    write_in(&mut b, tx, "INSERT INTO t VALUES (1)").unwrap();
    let commits = |a: &mut Engine| {
        cells(
            a,
            "SELECT xact_commit FROM pg_stat_database WHERE datname = current_database()",
        )
        .parse::<i64>()
        .unwrap()
    };
    let before = commits(&mut a);
    write(&mut a, "INSERT INTO t VALUES (2)");
    assert_eq!(commits(&mut a), before + 1);
    write(&mut a, "COMMIT");
    write_in(&mut b, tx, "COMMIT").unwrap();
    assert_eq!(cells(&mut a, "SELECT count(*) FROM t"), "2");
}

/// A deferred foreign key is checked against what COMMIT installs, not
/// against the transaction's last view: a parent another connection
/// deleted meanwhile fails the COMMIT (PostgreSQL 18: 23503), where SPG
/// installed the orphan.
#[test]
fn a_deferred_key_is_checked_against_what_the_commit_installs() {
    let mut r = root();
    let mut a = r.connect();
    let mut b = r.connect();
    write(&mut a, "CREATE TABLE p (id int PRIMARY KEY)");
    write(
        &mut a,
        "CREATE TABLE c (pid int REFERENCES p (id) DEFERRABLE INITIALLY DEFERRED)",
    );
    write(&mut a, "INSERT INTO p VALUES (1)");
    let tx = a.alloc_tx_id();
    write_in(&mut a, tx, "BEGIN").unwrap();
    write_in(&mut a, tx, "INSERT INTO c VALUES (1)").unwrap();
    write(&mut b, "DELETE FROM p WHERE id = 1");
    let got = write_in(&mut a, tx, "COMMIT");
    assert!(got.is_err(), "the COMMIT fails, got {got:?}");
    assert!(!a.is_tx_open(tx), "and ends the transaction");
    assert_eq!(cells(&mut a, "SELECT count(*) FROM c"), "0", "no orphan");
}

fn jobs(r: &mut Engine) -> (Engine, Engine) {
    let mut a = r.connect();
    let b = r.connect();
    write(&mut a, "CREATE TABLE jobs (id int PRIMARY KEY, taken int)");
    write(&mut a, "INSERT INTO jobs VALUES (1, 0), (2, 0), (3, 0)");
    (a, b)
}

fn first_cell(r: Result<QueryResult, EngineError>) -> String {
    match r {
        Ok(QueryResult::Rows { rows, .. }) => spg_engine::eval::value_to_text(&rows[0].values[0]),
        other => panic!("{other:?}"),
    }
}

/// The queue shape: each worker's subquery locks the job it picks and
/// skips the ones another worker holds. PostgreSQL 18 hands the second
/// worker job 2; SPG ignored the clause and made it wait for job 1.
#[test]
fn a_locking_subquery_skips_what_another_transaction_holds() {
    let mut r = root();
    let (mut a, mut b) = jobs(&mut r);
    let take = |n: i32| {
        format!(
            "UPDATE jobs SET taken = {n} WHERE id = (SELECT id FROM jobs WHERE taken = 0 \
             ORDER BY id LIMIT 1 FOR UPDATE SKIP LOCKED) RETURNING id"
        )
    };
    let ta = a.alloc_tx_id();
    write_in(&mut a, ta, "BEGIN").unwrap();
    assert_eq!(first_cell(write_in(&mut a, ta, &take(1))), "1");
    let tb = b.alloc_tx_id();
    write_in(&mut b, tb, "BEGIN").unwrap();
    assert_eq!(first_cell(write_in(&mut b, tb, &take(2))), "2");
    write_in(&mut a, ta, "COMMIT").unwrap();
    write_in(&mut b, tb, "COMMIT").unwrap();
    assert_eq!(
        cells(&mut a, "SELECT id, taken FROM jobs ORDER BY id"),
        "1:1,2:2,3:0"
    );
}

/// A locking clause in a scalar subquery and in a FROM subquery takes its
/// locks: another transaction's NOWAIT on those rows fails (PostgreSQL 18:
/// 55P03), where SPG let it through.
#[test]
fn locking_clauses_inside_subqueries_take_their_locks() {
    let mut r = root();
    let (mut a, mut b) = jobs(&mut r);
    let ta = a.alloc_tx_id();
    write_in(&mut a, ta, "BEGIN").unwrap();
    write_in(
        &mut a,
        ta,
        "SELECT (SELECT id FROM jobs WHERE id = 1 FOR UPDATE)",
    )
    .unwrap();
    write_in(
        &mut a,
        ta,
        "SELECT * FROM (SELECT id FROM jobs WHERE id = 3 FOR UPDATE) s",
    )
    .unwrap();
    let tb = b.alloc_tx_id();
    write_in(&mut b, tb, "BEGIN").unwrap();
    for id in [1, 3] {
        let got = write_in(
            &mut b,
            tb,
            &format!("SELECT id FROM jobs WHERE id = {id} FOR UPDATE NOWAIT"),
        );
        assert!(
            got.as_ref()
                .is_err_and(|e| e.to_string().contains("could not obtain lock")),
            "row {id} is held: {got:?}"
        );
        write_in(&mut b, tb, "ROLLBACK").unwrap();
        write_in(&mut b, tb, "BEGIN").unwrap();
    }
    let got = write_in(
        &mut b,
        tb,
        "SELECT id FROM jobs WHERE id = 2 FOR UPDATE NOWAIT",
    );
    assert!(got.is_ok(), "row 2 is free: {got:?}");
    write_in(&mut b, tb, "ROLLBACK").unwrap();
    write_in(&mut a, ta, "ROLLBACK").unwrap();
}

/// What SPG cannot enforce yet is said, not swallowed: a locking subquery
/// inside another correlated subquery runs unlocked, with a notice.
#[test]
fn an_unenforced_locking_subquery_says_so() {
    let mut r = root();
    let (mut a, _b) = jobs(&mut r);
    let ta = a.alloc_tx_id();
    write_in(&mut a, ta, "BEGIN").unwrap();
    let _ = a.take_notices();
    write_in(
        &mut a,
        ta,
        "SELECT j.id FROM jobs j WHERE EXISTS (SELECT 1 FROM jobs m WHERE m.id = j.id \
         AND m.taken = (SELECT k.taken FROM jobs k WHERE k.id = m.id FOR UPDATE))",
    )
    .unwrap();
    let notices: Vec<String> = a.take_notices().iter().map(|n| format!("{n:?}")).collect();
    assert!(
        notices.iter().any(|n| n.contains("NOT enforced")),
        "the client is told: {notices:?}"
    );
    write_in(&mut a, ta, "ROLLBACK").unwrap();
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
