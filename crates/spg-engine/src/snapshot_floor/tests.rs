use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

use spg_storage::row_header::current_version;

use crate::{Engine, EngineError, QueryResult, TxId};

mod cursors;
mod frame;
mod numbers;

const REPEATABLE_READ: &str = "ISOLATION LEVEL REPEATABLE READ";

fn text(r: QueryResult) -> String {
    let QueryResult::Rows { rows, .. } = r else {
        return String::new();
    };
    let cells = |r: &spg_storage::Row| {
        let cells: Vec<String> = r.values.iter().map(crate::eval::value_to_text).collect();
        cells.join(":")
    };
    rows.iter().map(cells).collect::<Vec<_>>().join(",")
}

fn run(e: &mut Engine, sql: &str) -> String {
    text(
        e.enter_write()
            .execute(sql)
            .unwrap_or_else(|x| panic!("{sql}: {x:?}")),
    )
}

fn run_in(e: &mut Engine, tx: TxId, sql: &str) -> String {
    text(
        e.enter_write()
            .execute_in(sql, tx)
            .unwrap_or_else(|x| panic!("{sql}: {x:?}")),
    )
}

fn begin(e: &mut Engine, level: &str) -> TxId {
    let tx = e.alloc_tx_id();
    run_in(e, tx, &format!("BEGIN {level}"));
    e.begin_row_redo(tx);
    tx
}

/// Three connections to one database with 300 rows in `t`.
fn three() -> (Engine, Engine, Engine) {
    let mut root = Engine::new();
    root.detach_world();
    let mut c = root.connect();
    run(&mut c, "CREATE TABLE t (id int PRIMARY KEY, name text)");
    run(
        &mut c,
        "INSERT INTO t SELECT g, 'old' FROM generate_series(1, 300) g",
    );
    (root.connect(), root.connect(), c)
}

/// A transaction in flight that replaced most of `t`, and its version.
fn writer(a: &mut Engine) -> (TxId, u64) {
    let tx = begin(a, "");
    run_in(a, tx, "DELETE FROM t WHERE id = 1");
    run_in(
        a,
        tx,
        "UPDATE t SET name = 'new' WHERE id BETWEEN 2 AND 200",
    );
    (tx, a.tx_writer_versions[&tx])
}

fn held(e: &Engine, tx: TxId) -> Option<u64> {
    e.shared.tx_versions.lock().held.get(&tx).copied()
}

/// Nothing holds the floor, and a VACUUM takes every dead version.
fn nothing_held(c: &mut Engine) {
    assert!(
        c.shared.tx_versions.lock().held.is_empty(),
        "an entry stays"
    );
    // other tests hand out versions meanwhile
    let before = current_version();
    let floor = c.vacuum_oldest_active();
    assert!((before..=current_version()).contains(&floor), "{floor}");
    run(c, "DELETE FROM t WHERE id = 5");
    let dead = |c: &mut Engine| c.enter_read().catalog().get("t").expect("t").dead_rows();
    assert!(dead(c) > 0);
    run(c, "VACUUM t");
    assert_eq!(dead(c), 0);
}

/// B holds a snapshot with A's version in flight; A has committed.
fn holder() -> (Engine, Engine, TxId, u64) {
    let (mut a, mut b, c) = three();
    let (tx, w) = writer(&mut a);
    let reader = begin(&mut b, REPEATABLE_READ);
    run_in(&mut a, tx, "COMMIT");
    (b, c, reader, w)
}

#[test]
fn a_held_snapshot_holds_the_floor_at_what_was_in_flight() {
    let (_b, c, _tx, w) = holder();
    let floor = c.vacuum_oldest_active();
    assert!(floor <= w, "the floor {floor} is above {w}");
}

#[test]
fn commit_and_rollback_release_the_floor() {
    for end in ["COMMIT", "ROLLBACK"] {
        let (mut b, mut c, tx, w) = holder();
        assert!(held(&b, tx).is_some_and(|h| h <= w));
        run_in(&mut b, tx, end);
        nothing_held(&mut c);
    }
}

#[test]
fn an_abandoned_transaction_releases_the_floor() {
    let (mut b, mut c, tx, w) = holder();
    assert!(held(&b, tx).is_some_and(|h| h <= w));
    b.enter_write().abandon_tx(tx);
    nothing_held(&mut c);
}

#[test]
fn an_installed_snapshot_releases_the_floor_and_the_exports() {
    let (mut b, mut c, tx, w) = holder();
    let id = run_in(&mut b, tx, "SELECT pg_export_snapshot()");
    assert!(held(&b, tx).is_some_and(|h| h <= w));
    let image = c.enter_read().snapshot();
    b.enter_write().install_snapshot(&image).unwrap();
    nothing_held(&mut c);
    let importer = begin(&mut c, REPEATABLE_READ);
    let refused = c
        .enter_write()
        .execute_in(&format!("SET TRANSACTION SNAPSHOT '{id}'"), importer);
    match refused {
        Err(EngineError::Raised { sqlstate, message }) => {
            assert_eq!(sqlstate, "42704");
            assert_eq!(message, format!("snapshot \"{id}\" does not exist"));
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_level_set_again_replaces_what_is_held() {
    let (mut a, mut b, mut c) = three();
    let (tx, w) = writer(&mut a);
    run(
        &mut b,
        "SET default_transaction_isolation = 'repeatable read'",
    );
    let reader = begin(&mut b, "");
    assert_eq!(held(&b, reader), Some(w));
    run_in(&mut a, tx, "COMMIT");
    run_in(
        &mut b,
        reader,
        "SET TRANSACTION ISOLATION LEVEL SERIALIZABLE",
    );
    let snapshot = b.tx_catalogs[&reader].cached_snapshot.as_ref();
    let oldest = snapshot.expect("a snapshot").oldest_active;
    assert!(oldest > w);
    assert_eq!(held(&b, reader), Some(oldest));
    run_in(&mut b, reader, "COMMIT");
    nothing_held(&mut c);
}

#[test]
fn an_exported_snapshot_holds_the_floor_for_both() {
    let (mut a, mut b, mut c) = three();
    let mut x = c.connect();
    let (tx, w) = writer(&mut a);
    let exporter = begin(&mut x, "");
    let id = run_in(&mut x, exporter, "SELECT pg_export_snapshot()");
    let exported = held(&x, exporter);
    assert!(exported.is_some_and(|h| h <= w), "{exported:?}, {w}");
    run_in(&mut a, tx, "COMMIT");
    let importer = begin(&mut b, REPEATABLE_READ);
    assert!(held(&b, importer).is_some_and(|h| h > w));
    run_in(
        &mut b,
        importer,
        &format!("SET TRANSACTION SNAPSHOT '{id}'"),
    );
    assert_eq!(held(&b, importer), exported);
    run_in(&mut x, exporter, "COMMIT");
    assert_eq!(held(&b, importer), exported);
    assert!(c.vacuum_oldest_active() <= w);
    run_in(&mut b, importer, "COMMIT");
    nothing_held(&mut c);
}

/// The statement runs in a read section, on the transaction's own copy, and
/// reads by a view taken before its WITH query wrote.
#[test]
fn an_export_beside_a_with_that_writes_holds_the_floor() {
    let (mut a, mut b, mut c) = three();
    run(&mut c, "CREATE TABLE other (i int)");
    let (tx, w) = writer(&mut a);
    let exporter = begin(&mut b, "");
    run_in(&mut b, exporter, "CREATE TABLE z (i int)");
    let sql = "WITH x AS (INSERT INTO other VALUES (1) RETURNING 1) \
               SELECT pg_export_snapshot() FROM x";
    let id = text(b.enter_read().execute_in(sql, exporter).expect("exported"));
    assert!(held(&b, exporter).is_some_and(|h| h <= w));
    run_in(&mut a, tx, "COMMIT");
    run(&mut c, "VACUUM t");
    let importer = begin(&mut c, REPEATABLE_READ);
    run_in(
        &mut c,
        importer,
        &format!("SET TRANSACTION SNAPSHOT '{id}'"),
    );
    let old = "SELECT count(*) FROM t WHERE name = 'old'";
    assert_eq!(run_in(&mut c, importer, old), "300");
    run_in(&mut c, importer, "COMMIT");
    run_in(&mut b, exporter, "ROLLBACK");
    nothing_held(&mut c);
}

/// A routine called beside a data-modifying WITH opens the cursors.
fn cursor_of_a_routine(volatility: &str, on_a_copy: bool) {
    let (mut a, mut b, mut c) = three();
    run(&mut c, "CREATE TABLE other (i int)");
    run(
        &mut c,
        &format!(
            "CREATE FUNCTION opencur() RETURNS int LANGUAGE plpgsql {volatility} AS $$ \
             DECLARE cu refcursor := 'cu'; cu2 refcursor := 'cu2'; \
             BEGIN OPEN cu FOR SELECT id, name FROM t; \
             OPEN cu2 FOR SELECT i FROM other; RETURN 1; END $$"
        ),
    );
    let (tx, w) = writer(&mut a);
    let reader = begin(&mut b, "");
    run_in(&mut b, reader, "INSERT INTO other VALUES (0)");
    let sql = "WITH x AS (INSERT INTO other VALUES (1) RETURNING 1) SELECT opencur() FROM x";
    if on_a_copy {
        run_in(&mut b, reader, "CREATE TABLE z (i int)");
        let read = b.enter_read().execute_in(sql, reader);
        assert!(
            matches!(read, Err(EngineError::NeedsWriteSection)),
            "{read:?}"
        );
    }
    run_in(&mut b, reader, sql);
    let kept = held(&b, reader);
    run_in(&mut a, tx, "COMMIT");
    let floor = c.vacuum_oldest_active();
    run(&mut c, "VACUUM t");
    let rows = run_in(&mut b, reader, "FETCH ALL FROM cu");
    let mut rows: Vec<&str> = rows.split(',').collect();
    rows.sort_unstable();
    let mut all: Vec<String> = (1..=300).map(|i| format!("{i}:old")).collect();
    all.sort_unstable();
    let other = run_in(&mut b, reader, "FETCH ALL FROM cu2");
    assert_eq!((rows.len(), other.as_str()), (300, "0,1"));
    assert_eq!(rows, all);
    assert!(kept.is_some_and(|h| h <= w), "{kept:?}, {w}");
    assert!(floor <= w, "{floor}, {w}");
    run_in(&mut b, reader, "COMMIT");
    nothing_held(&mut c);
}

#[test]
fn a_volatile_routines_cursor_holds_the_floor() {
    cursor_of_a_routine("VOLATILE", false);
}

#[test]
fn a_stable_routines_cursor_holds_the_floor() {
    cursor_of_a_routine("STABLE", false);
}

/// On the copy the transaction works on. The WITH alone would run beside
/// readers; with the routine it asks for the section nobody else is in.
#[test]
fn a_routines_cursor_on_a_copy_holds_the_floor() {
    cursor_of_a_routine("VOLATILE", true);
    cursor_of_a_routine("STABLE", true);
}
