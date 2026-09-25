//! 9.2.0 — a foreign-key check decides on the rows that are there, and
//! waits for a transaction still inserting or removing one.
//!
//! Every version of a referencing row used to count, the dead ones too: a
//! parent whose child had been deleted could not be deleted. And no check
//! waited: a child could be inserted against a parent another transaction
//! was deleting, and both committed (an orphan, in every release checked
//! back to 8.0.4). PostgreSQL 18 makes the second writer wait and then
//! decides on the first one's outcome; each shape here was measured there.
//! A wait is `LockWouldBlock`: the host runs the statement again once the
//! other transaction has ended.

use spg_engine::{Engine, EngineError, QueryResult, TxId};

fn setup() -> (Engine, Engine, Engine) {
    let mut root = Engine::new();
    root.detach_world();
    let mut a = root.connect();
    let b = root.connect();
    for sql in [
        "CREATE TABLE p (id int PRIMARY KEY, v int)",
        "CREATE TABLE c (id int PRIMARY KEY, pid int REFERENCES p (id))",
        "INSERT INTO p VALUES (1, 0), (2, 0)",
        "INSERT INTO c VALUES (7, 2)",
    ] {
        a.enter_write().execute(sql).expect(sql);
    }
    (root, a, b)
}

/// A transaction in place: BEGIN, then the host's row-redo switch.
fn begin(e: &mut Engine) -> TxId {
    let tx = e.alloc_tx_id();
    e.enter_read().execute_in("BEGIN", tx).unwrap();
    e.begin_row_redo(tx);
    tx
}

fn w(e: &mut Engine, tx: TxId, sql: &str) -> Result<QueryResult, EngineError> {
    e.enter_write().execute_in(sql, tx)
}

fn auto(e: &mut Engine, sql: &str) -> Result<QueryResult, EngineError> {
    e.enter_write().execute(sql)
}

fn state(e: &mut Engine) -> String {
    let mut s = e.enter_read();
    let one = |s: &mut spg_engine::Section<'_>, sql: &str| match s.execute_readonly(sql).unwrap() {
        QueryResult::Rows { rows, .. } => rows.first().map_or(String::new(), |r| {
            spg_engine::eval::value_to_text(&r.values[0])
        }),
        other => panic!("{other:?}"),
    };
    let p = one(
        &mut s,
        "SELECT coalesce(string_agg(id::text, ',' ORDER BY id), '-') FROM p",
    );
    let c = one(
        &mut s,
        "SELECT coalesce(string_agg(id || ':' || pid, ',' ORDER BY id), '-') FROM c",
    );
    format!("{p} / {c}")
}

fn is_fk_violation(r: &Result<QueryResult, EngineError>) -> bool {
    matches!(r, Err(e) if e.to_string().contains("violates foreign key constraint"))
}

#[test]
fn a_deleted_child_no_longer_holds_its_parent() {
    let (_root, mut a, _b) = setup();
    auto(&mut a, "DELETE FROM c WHERE id = 7").unwrap();
    auto(&mut a, "DELETE FROM p WHERE id = 2").expect("no child refers to 2 any more");
    // An updated child holds only the parent its current version names.
    auto(&mut a, "INSERT INTO c VALUES (8, 1)").unwrap();
    auto(&mut a, "UPDATE c SET id = 9 WHERE id = 8").unwrap();
    assert!(is_fk_violation(&auto(&mut a, "DELETE FROM p WHERE id = 1")));
    assert_eq!(state(&mut a), "1 / 9:1");
}

#[test]
fn adding_a_foreign_key_checks_the_rows_that_are_there() {
    let (_root, mut a, _b) = setup();
    auto(&mut a, "CREATE TABLE d (id int PRIMARY KEY, pid int)").unwrap();
    auto(&mut a, "INSERT INTO d VALUES (1, 99), (2, 1)").unwrap();
    auto(&mut a, "DELETE FROM d WHERE id = 1").unwrap();
    auto(
        &mut a,
        "ALTER TABLE d ADD FOREIGN KEY (pid) REFERENCES p (id)",
    )
    .expect("the row naming 99 is deleted");
}

#[test]
fn a_child_waits_for_the_parents_delete_and_is_refused_when_it_commits() {
    let (_root, mut a, mut b) = setup();
    let tx = begin(&mut a);
    w(&mut a, tx, "DELETE FROM p WHERE id = 1").unwrap();
    let got = auto(&mut b, "INSERT INTO c VALUES (1, 1)");
    assert!(matches!(got, Err(EngineError::LockWouldBlock)), "{got:?}");
    w(&mut a, tx, "COMMIT").unwrap();
    assert!(is_fk_violation(&auto(
        &mut b,
        "INSERT INTO c VALUES (1, 1)"
    )));
    assert_eq!(state(&mut b), "2 / 7:2");
}

#[test]
fn a_child_waits_for_the_parents_delete_and_goes_in_when_it_rolls_back() {
    let (_root, mut a, mut b) = setup();
    let tx = begin(&mut a);
    w(&mut a, tx, "DELETE FROM p WHERE id = 1").unwrap();
    assert!(matches!(
        auto(&mut b, "INSERT INTO c VALUES (1, 1)"),
        Err(EngineError::LockWouldBlock)
    ));
    w(&mut a, tx, "ROLLBACK").unwrap();
    auto(&mut b, "INSERT INTO c VALUES (1, 1)").unwrap();
    assert_eq!(state(&mut b), "1,2 / 1:1,7:2");
}

#[test]
fn a_child_waits_for_a_parent_whose_key_changes() {
    let (_root, mut a, mut b) = setup();
    let tx = begin(&mut a);
    w(&mut a, tx, "UPDATE p SET id = 3 WHERE id = 1").unwrap();
    assert!(matches!(
        auto(&mut b, "INSERT INTO c VALUES (1, 1)"),
        Err(EngineError::LockWouldBlock)
    ));
    w(&mut a, tx, "COMMIT").unwrap();
    assert!(is_fk_violation(&auto(
        &mut b,
        "INSERT INTO c VALUES (1, 1)"
    )));
    assert_eq!(state(&mut b), "2,3 / 7:2");
}

#[test]
fn a_child_does_not_wait_for_an_update_that_keeps_the_key() {
    let (_root, mut a, mut b) = setup();
    let tx = begin(&mut a);
    w(&mut a, tx, "UPDATE p SET v = 9 WHERE id = 1").unwrap();
    auto(&mut b, "INSERT INTO c VALUES (1, 1)").expect("the key stays");
    w(&mut a, tx, "COMMIT").unwrap();
    assert_eq!(state(&mut b), "1,2 / 1:1,7:2");
}

#[test]
fn a_parent_delete_waits_for_a_child_still_being_inserted() {
    let (_root, mut a, mut b) = setup();
    let tx = begin(&mut a);
    w(&mut a, tx, "INSERT INTO c VALUES (1, 1)").unwrap();
    assert!(matches!(
        auto(&mut b, "DELETE FROM p WHERE id = 1"),
        Err(EngineError::LockWouldBlock)
    ));
    w(&mut a, tx, "ROLLBACK").unwrap();
    auto(&mut b, "DELETE FROM p WHERE id = 1").expect("the child never was");
    assert_eq!(state(&mut b), "2 / 7:2");
}

#[test]
fn a_parent_delete_waits_for_a_child_moving_onto_it() {
    let (_root, mut a, mut b) = setup();
    let tx = begin(&mut a);
    w(&mut a, tx, "UPDATE c SET pid = 1 WHERE id = 7").unwrap();
    assert!(matches!(
        auto(&mut b, "DELETE FROM p WHERE id = 1"),
        Err(EngineError::LockWouldBlock)
    ));
    w(&mut a, tx, "COMMIT").unwrap();
    assert!(is_fk_violation(&auto(&mut b, "DELETE FROM p WHERE id = 1")));
    assert_eq!(state(&mut b), "1,2 / 7:1");
}

/// A deferred key is checked at COMMIT; a parent another transaction is
/// deleting makes that COMMIT wait, and then fail, as in PostgreSQL 18
/// (measured: the COMMIT waited 1.4 s, then 23503; no row survived).
#[test]
fn a_deferred_check_at_commit_waits_for_the_parents_delete() {
    let mut root = Engine::new();
    root.detach_world();
    let mut a = root.connect();
    let mut b = root.connect();
    for sql in [
        "CREATE TABLE p (id int PRIMARY KEY, v int)",
        "CREATE TABLE c (id int PRIMARY KEY, pid int REFERENCES p (id) DEFERRABLE INITIALLY DEFERRED)",
        "INSERT INTO p VALUES (1, 0)",
    ] {
        a.enter_write().execute(sql).expect(sql);
    }
    let tx = begin(&mut a);
    w(&mut a, tx, "DELETE FROM p WHERE id = 1").unwrap();
    let child = begin(&mut b);
    w(&mut b, child, "INSERT INTO c VALUES (1, 1)").expect("deferred: not checked yet");
    let got = w(&mut b, child, "COMMIT");
    assert!(matches!(got, Err(EngineError::LockWouldBlock)), "{got:?}");
    w(&mut a, tx, "COMMIT").unwrap();
    assert!(is_fk_violation(&w(&mut b, child, "COMMIT")));
    assert_eq!(state(&mut b), "- / -");
}

/// The narrow case: a child's row is written but its section has not yet
/// published it when a parent DELETE, latching only the parent table,
/// looks for children. The child's check left a claim on the key, so the
/// DELETE waits; once the child's row is published it is refused.
#[test]
fn a_parent_delete_waits_for_a_child_not_yet_published() {
    let (root, mut a, mut b) = setup();
    let mut other = root.connect();
    let _reader = other.enter_read(); // so the child's section shares
    {
        let mut child = a.enter_rows(vec![String::from("c")]);
        child.execute("INSERT INTO c VALUES (1, 1)").unwrap();
        let got = b
            .enter_rows(vec![String::from("p")])
            .execute("DELETE FROM p WHERE id = 1");
        assert!(matches!(got, Err(EngineError::LockWouldBlock)), "{got:?}");
    }
    assert!(is_fk_violation(
        &b.enter_rows(vec![String::from("p")])
            .execute("DELETE FROM p WHERE id = 1")
    ));
}

/// A statement outside a transaction holds the keys it relied on only
/// until its section ends: one that failed after its foreign-key check
/// (here a CHECK refuses its second row) leaves no child, and once its
/// section is over a parent DELETE goes through.
#[test]
fn a_failed_statement_lets_go_of_its_keys_when_its_section_ends() {
    let (_root, mut a, mut b) = setup();
    a.enter_write()
        .execute("ALTER TABLE c ADD CHECK (id < 100)")
        .unwrap();
    let failed = a
        .enter_write()
        .execute("INSERT INTO c VALUES (1, 1), (200, 1)");
    assert!(failed.is_err(), "{failed:?}");
    b.enter_write()
        .execute("DELETE FROM p WHERE id = 1")
        .expect("no child references 1, and no one holds it");
    assert_eq!(state(&mut b), "2 / 7:2");
}
