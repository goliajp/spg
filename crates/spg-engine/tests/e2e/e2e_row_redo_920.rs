//! 9.2.0 (S1) — a transaction logged as the rows it committed replays to
//! exactly those rows.
//!
//! A statement replayed runs again: `random()` draws again, `now()` reads
//! the replay's clock, and an UPDATE reads what the replay has applied by
//! then. Row changes carry the values themselves, addressed by key.

use spg_engine::{Engine, IMPLICIT_TX, QueryResult};

const SCHEMA: &[&str] = &[
    "CREATE TABLE p (id int PRIMARY KEY, v text, r double precision, at timestamptz)",
    "CREATE TABLE u (a int NOT NULL, b int NOT NULL, note text, UNIQUE (a, b))",
    "CREATE INDEX p_v ON p (v)",
    "INSERT INTO p VALUES (1, 'one', 0, NULL), (2, 'two', 0, NULL), (3, 'three', 0, NULL)",
    "INSERT INTO u VALUES (1, 1, 'x'), (1, 2, 'y')",
];

/// A clock that moves on every reading, so the live engine and the replica
/// never read the same instant: a replayed `now()` would differ.
fn ticking() -> i64 {
    static AT: std::sync::atomic::AtomicI64 =
        std::sync::atomic::AtomicI64::new(1_700_000_000_000_000);
    AT.fetch_add(1_000, std::sync::atomic::Ordering::Relaxed)
}

fn fresh() -> Engine {
    let mut e = Engine::new().with_clock(ticking);
    for sql in SCHEMA {
        e.execute_in(sql, IMPLICIT_TX).expect(sql);
    }
    e
}

fn rows(e: &mut Engine, sql: &str) -> String {
    match e.execute_in(sql, IMPLICIT_TX).expect(sql) {
        QueryResult::Rows { rows, .. } => format!("{rows:?}"),
        other => panic!("{sql}: {other:?}"),
    }
}

fn state(e: &mut Engine) -> String {
    format!(
        "{}\n{}",
        rows(e, "SELECT * FROM p ORDER BY id"),
        rows(e, "SELECT * FROM u ORDER BY a, b")
    )
}

/// Run `body` in a row-redo transaction on `e` and commit it; the row
/// changes its COMMIT left.
fn committed(e: &mut Engine, body: &[&str]) -> Vec<spg_storage::keyed_redo::TableChanges> {
    let tx = e.alloc_tx_id();
    e.execute_in("BEGIN", tx).unwrap();
    e.begin_row_redo(tx);
    for sql in body {
        e.execute_in(sql, tx).expect(sql);
    }
    e.execute_in("COMMIT", tx).unwrap();
    e.take_committed_row_changes()
        .expect("a row-redo transaction's COMMIT leaves its changes")
}

#[test]
fn a_committed_transaction_replays_to_the_rows_it_committed() {
    let mut live = fresh();
    let changes = committed(
        &mut live,
        &[
            "UPDATE p SET r = random(), at = now() WHERE id = 1",
            "UPDATE p SET v = 'TWO' WHERE id = 2",
            "UPDATE p SET v = 'twice' WHERE id = 2",
            "DELETE FROM p WHERE id = 3",
            "INSERT INTO p VALUES (4, 'four', random(), now())",
            "INSERT INTO p VALUES (5, 'gone', 0, NULL)",
            "DELETE FROM p WHERE id = 5",
            "UPDATE p SET id = 30 WHERE id = 4",
            "UPDATE u SET note = 'z' WHERE a = 1 AND b = 2",
            "INSERT INTO u VALUES (2, 1, NULL)",
        ],
    );
    let mut replica = fresh();
    replica.replay_row_changes(None, &changes).expect("replays");
    assert_eq!(state(&mut replica), state(&mut live));
    // Through the index as well as by scan.
    assert_eq!(
        rows(&mut replica, "SELECT id FROM p WHERE v = 'twice'"),
        rows(&mut live, "SELECT id FROM p WHERE v = 'twice'")
    );
}

#[test]
fn a_transaction_that_wrote_nothing_leaves_no_changes() {
    let mut live = fresh();
    let changes = committed(
        &mut live,
        &["SELECT * FROM p", "UPDATE p SET v = v WHERE id = 99"],
    );
    assert!(changes.is_empty(), "{changes:?}");
}

#[test]
fn a_change_whose_row_is_missing_is_refused() {
    let mut live = fresh();
    let changes = committed(&mut live, &["DELETE FROM p WHERE id = 2"]);
    let mut replica = fresh();
    replica
        .execute_in("DELETE FROM p WHERE id = 2", IMPLICIT_TX)
        .unwrap();
    assert!(
        replica.replay_row_changes(None, &changes).is_err(),
        "a delete of a row the replica does not have must refuse"
    );
}

#[test]
fn the_rows_so_far_and_the_statements_after_replay_to_the_same_rows() {
    let mut live = fresh();
    let tx = live.alloc_tx_id();
    live.execute_in("BEGIN", tx).unwrap();
    live.begin_row_redo(tx);
    live.execute_in("UPDATE p SET v = 'uno' WHERE id = 1", tx)
        .unwrap();
    let so_far = live.row_changes_so_far(tx).unwrap();
    live.end_row_redo(tx);
    let after = "UPDATE p SET v = v || '!' WHERE id <= 2";
    live.execute_in(after, tx).unwrap();
    live.execute_in("COMMIT", tx).unwrap();
    assert!(
        live.take_committed_row_changes().is_none(),
        "a transaction that left row-redo mode is logged as its statements"
    );

    let mut replica = fresh();
    let rtx = replica.alloc_tx_id();
    replica.execute_in("BEGIN", rtx).unwrap();
    replica.replay_row_changes(Some(rtx), &so_far).unwrap();
    replica.execute_in(after, rtx).unwrap();
    replica.execute_in("COMMIT", rtx).unwrap();
    assert_eq!(state(&mut replica), state(&mut live));
}

/// In row-redo mode a transaction may write, in a read section, only
/// tables whose rows a log reader can name; a write to any other is sent to
/// a write section before it does anything, which is where the host logs
/// the rows so far and leaves row-redo mode.
#[test]
fn a_table_without_a_replica_identity_sends_the_statement_to_a_write_section() {
    let mut root = Engine::new();
    root.detach_world();
    let mut a = root.connect();
    for sql in [
        "CREATE TABLE p (id int PRIMARY KEY, v text)",
        "CREATE TABLE k (x int)",
    ] {
        a.enter_write().execute(sql).expect(sql);
    }
    let tx = a.alloc_tx_id();
    a.enter_write().execute_in("BEGIN", tx).unwrap();
    a.begin_row_redo(tx);
    a.enter_read()
        .execute_in("INSERT INTO p VALUES (1, 'one')", tx)
        .expect("a keyed table stays in the read section");
    let got = a.enter_read().execute_in("INSERT INTO k VALUES (1)", tx);
    assert!(
        matches!(got, Err(spg_engine::EngineError::NeedsWriteSection)),
        "{got:?}"
    );
    a.end_row_redo(tx);
    a.enter_read()
        .execute_in("INSERT INTO k VALUES (1)", tx)
        .expect("out of row-redo mode it shares the database as before");
    a.enter_write().execute_in("COMMIT", tx).unwrap();
}

/// A statement of a row-redo transaction that has to run alone — one whose
/// rows cannot be named — hands the rows so far to the host, and the
/// transaction is logged as statements from then on.
#[test]
fn a_statement_run_alone_hands_over_the_rows_so_far() {
    let mut root = Engine::new();
    root.detach_world();
    let mut a = root.connect();
    for sql in [
        "CREATE TABLE p (id int PRIMARY KEY, v text)",
        "CREATE TABLE k (x int)",
    ] {
        a.enter_write().execute(sql).expect(sql);
    }
    let tx = a.alloc_tx_id();
    a.enter_write().execute_in("BEGIN", tx).unwrap();
    a.begin_row_redo(tx);
    a.enter_read()
        .execute_in("INSERT INTO p VALUES (1, 'one')", tx)
        .unwrap();
    assert!(a.take_row_redo_handover().is_none());
    {
        let mut w = a.enter_write();
        w.execute_in("INSERT INTO k VALUES (1)", tx).unwrap();
        let rows = w
            .take_row_redo_handover()
            .expect("the write section hands the rows over");
        assert_eq!(rows.len(), 1, "{rows:?}");
        assert!(
            matches!(
                rows[0].changes[..],
                [spg_storage::keyed_redo::KeyedChange::Insert { .. }]
            ),
            "{rows:?}"
        );
    }
    assert!(!a.tx_row_redo(tx), "the transaction left row-redo mode");
    a.enter_write().execute_in("COMMIT", tx).unwrap();
    assert!(a.take_committed_row_changes().is_none());
}

/// A change names its table by catalog key: replayed in a session whose
/// search path puts another schema's table of the same name first, it
/// still lands in the table it was made in.
#[test]
fn a_change_lands_in_its_own_table_whatever_the_search_path() {
    let setup = |e: &mut Engine| {
        for sql in [
            "CREATE SCHEMA sa",
            "CREATE TABLE sa.p (id int PRIMARY KEY, v text)",
        ] {
            e.execute_in(sql, IMPLICIT_TX).expect(sql);
        }
    };
    let mut live = fresh();
    setup(&mut live);
    let changes = committed(&mut live, &["UPDATE p SET v = 'uno' WHERE id = 1"]);
    let mut replica = fresh();
    setup(&mut replica);
    replica
        .execute_in("SET search_path = sa, public", IMPLICIT_TX)
        .unwrap();
    replica.replay_row_changes(None, &changes).expect("replays");
    replica
        .execute_in("RESET search_path", IMPLICIT_TX)
        .unwrap();
    assert_eq!(state(&mut replica), state(&mut live));
    assert_eq!(
        rows(&mut replica, "SELECT count(*) FROM sa.p"),
        rows(&mut live, "SELECT count(*) FROM sa.p")
    );
}

/// 9.2.0 (S2) — each statement outside a transaction hands over its own
/// rows and nothing it did not write.
#[test]
fn an_autocommit_statement_hands_over_only_its_own_rows() {
    let mut root = Engine::new();
    root.detach_world();
    let mut a = root.connect();
    a.enter_write()
        .execute("CREATE TABLE p (id int PRIMARY KEY, v text)")
        .unwrap();
    for id in 1..=3 {
        let mut w = a.enter_write();
        w.request_row_redo();
        w.execute(&format!("INSERT INTO p VALUES ({id}, 'v{id}')"))
            .unwrap();
        let rows = w
            .take_committed_row_changes()
            .expect("an autocommit write on a keyed table leaves its rows");
        let n: usize = rows.iter().map(|t| t.changes.len()).sum();
        assert_eq!(n, 1, "statement {id} handed over {rows:?}");
    }
}
