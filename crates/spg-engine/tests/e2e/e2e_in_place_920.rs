//! 9.2.0 (N4) — a transaction that writes the committed tables in place.
//!
//! Its row versions carry its writer version (and its savepoints'), which
//! other connections' snapshots leave out while it runs; ROLLBACK takes
//! them back where they are; a checkpoint's image leaves them out.

use spg_engine::{Engine, EngineError, QueryResult, TxId};

fn root() -> Engine {
    let mut e = Engine::new();
    e.detach_world();
    e
}

fn cells(e: &mut Engine, sql: &str) -> String {
    let mut s = e.enter_read();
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

fn cells_in(e: &mut Engine, tx: TxId, sql: &str) -> String {
    match e
        .enter_read()
        .execute_in(sql, tx)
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

fn w(e: &mut Engine, tx: TxId, sql: &str) -> Result<QueryResult, EngineError> {
    e.enter_write().execute_in(sql, tx)
}

/// A transaction in place: BEGIN, then the host's row-redo switch.
fn begin(e: &mut Engine, iso: &str) -> TxId {
    let tx = e.alloc_tx_id();
    e.enter_read()
        .execute_in(&format!("BEGIN {iso}"), tx)
        .unwrap();
    e.begin_row_redo(tx);
    tx
}

fn setup(r: &Engine) -> (Engine, Engine) {
    let mut a = r.connect();
    let b = r.connect();
    for sql in [
        "CREATE TABLE p (id int PRIMARY KEY, v text)",
        "CREATE TABLE c (id int PRIMARY KEY, pid int REFERENCES p (id))",
        "INSERT INTO p VALUES (1, 'one'), (2, 'two')",
    ] {
        a.enter_write().execute(sql).expect(sql);
    }
    (a, b)
}

#[test]
fn others_see_its_rows_only_once_it_commits() {
    let r = root();
    let (mut a, mut b) = setup(&r);
    let tx = begin(&mut a, "");
    w(&mut a, tx, "INSERT INTO p VALUES (3, 'three')").unwrap();
    w(&mut a, tx, "DELETE FROM p WHERE id = 1").unwrap();
    w(&mut a, tx, "UPDATE p SET v = 'TWO' WHERE id = 2").unwrap();
    assert_eq!(
        cells_in(&mut a, tx, "SELECT * FROM p ORDER BY id"),
        "2:TWO,3:three"
    );
    assert_eq!(cells(&mut b, "SELECT * FROM p ORDER BY id"), "1:one,2:two");
    w(&mut a, tx, "COMMIT").unwrap();
    assert_eq!(
        cells(&mut b, "SELECT * FROM p ORDER BY id"),
        "2:TWO,3:three"
    );
}

#[test]
fn rollback_takes_its_rows_back_and_frees_its_keys() {
    let r = root();
    let (mut a, mut b) = setup(&r);
    let tx = begin(&mut a, "");
    w(&mut a, tx, "INSERT INTO p VALUES (3, 'three')").unwrap();
    w(&mut a, tx, "DELETE FROM p WHERE id = 1").unwrap();
    w(&mut a, tx, "UPDATE p SET id = 20 WHERE id = 2").unwrap();
    w(&mut a, tx, "ROLLBACK").unwrap();
    assert_eq!(cells(&mut b, "SELECT * FROM p ORDER BY id"), "1:one,2:two");
    b.enter_write()
        .execute("INSERT INTO p VALUES (3, 'b'), (20, 'b')")
        .expect("the keys the rolled-back transaction wrote are free");
    assert_eq!(
        cells(&mut b, "SELECT count(*) FROM p WHERE id = 2"),
        "1",
        "through the index"
    );
}

#[test]
fn savepoints_take_back_exactly_what_came_after_them() {
    let r = root();
    let (mut a, mut b) = setup(&r);
    let tx = begin(&mut a, "");
    w(&mut a, tx, "INSERT INTO p VALUES (3, 'three')").unwrap();
    a.enter_read().execute_in("SAVEPOINT s1", tx).unwrap();
    w(&mut a, tx, "DELETE FROM p WHERE id = 1").unwrap();
    w(&mut a, tx, "UPDATE p SET v = 'x' WHERE id = 3").unwrap();
    a.enter_read().execute_in("SAVEPOINT s2", tx).unwrap();
    w(&mut a, tx, "INSERT INTO p VALUES (4, 'four')").unwrap();
    a.enter_read()
        .execute_in("RELEASE SAVEPOINT s2", tx)
        .unwrap();
    assert_eq!(
        cells_in(&mut a, tx, "SELECT * FROM p ORDER BY id"),
        "2:two,3:x,4:four"
    );
    w(&mut a, tx, "ROLLBACK TO SAVEPOINT s1").unwrap();
    assert_eq!(
        cells_in(&mut a, tx, "SELECT * FROM p ORDER BY id"),
        "1:one,2:two,3:three",
        "s1 is back, and the released s2 went with what followed s1"
    );
    w(&mut a, tx, "INSERT INTO p VALUES (5, 'five')").unwrap();
    w(&mut a, tx, "COMMIT").unwrap();
    assert_eq!(
        cells(&mut b, "SELECT * FROM p ORDER BY id"),
        "1:one,2:two,3:three,5:five"
    );
    // What it logs is what it committed: the rows before s1 and after the
    // ROLLBACK TO, none of what was taken back.
    let rows = a
        .take_committed_row_changes()
        .expect("the COMMIT left its rows");
    let changes: Vec<String> = rows
        .iter()
        .flat_map(|t| t.changes.iter().map(|c| format!("{c:?}")))
        .collect();
    assert_eq!(changes.len(), 2, "{changes:?}");
    assert!(
        changes.iter().all(|c| c.starts_with("Insert")),
        "{changes:?}"
    );
}

#[test]
fn an_image_taken_while_it_runs_leaves_its_rows_out() {
    let r = root();
    let (mut a, _b) = setup(&r);
    let tx = begin(&mut a, "");
    w(&mut a, tx, "INSERT INTO p VALUES (3, 'three')").unwrap();
    w(&mut a, tx, "DELETE FROM p WHERE id = 1").unwrap();
    let image = a.enter_write().snapshot();
    let mut restored = Engine::restore_envelope(&image).expect("the image loads");
    // Ids, not a count: an image that kept the in-flight rows would hold
    // 2 and 3 — also two rows.
    assert_eq!(
        cells(
            &mut restored,
            "SELECT string_agg(id::text, ',' ORDER BY id) FROM p"
        ),
        "1,2",
        "as committed: 1 still there, the uncommitted 3 not"
    );
    w(&mut a, tx, "ROLLBACK").unwrap();
}

#[test]
fn a_repeatable_read_update_of_a_row_changed_since_its_snapshot_fails() {
    let r = root();
    let (mut a, mut b) = setup(&r);
    let tx = begin(&mut a, "ISOLATION LEVEL REPEATABLE READ");
    assert_eq!(cells_in(&mut a, tx, "SELECT v FROM p WHERE id = 1"), "one");
    b.enter_write()
        .execute("UPDATE p SET v = 'b' WHERE id = 1")
        .unwrap();
    let got = w(&mut a, tx, "UPDATE p SET v = 'a' WHERE id = 1");
    assert!(
        matches!(got, Err(EngineError::SerializationFailure(_))),
        "PostgreSQL 18: could not serialize access due to concurrent update; got {got:?}"
    );
    let _ = w(&mut a, tx, "ROLLBACK"); // the transaction failed; this ends it
    assert_eq!(cells(&mut b, "SELECT v FROM p WHERE id = 1"), "b");
}

#[test]
fn a_parent_another_transaction_has_not_committed_satisfies_no_foreign_key() {
    let r = root();
    let (mut a, mut b) = setup(&r);
    let tx = begin(&mut a, "");
    w(&mut a, tx, "INSERT INTO p VALUES (9, 'nine')").unwrap();
    let got = b.enter_write().execute("INSERT INTO c VALUES (1, 9)");
    assert!(got.is_err(), "an uncommitted parent is not there: {got:?}");
    w(&mut a, tx, "ROLLBACK").unwrap();
    assert_eq!(cells(&mut b, "SELECT count(*) FROM c"), "0", "no orphan");
}
