//! 9.2.0 — vacuum keeps the row versions a held snapshot still sees.
//!
//! A snapshot taken while a transaction is in flight goes on reading the
//! versions that transaction replaced after it has committed. The vacuum
//! floor counted such a snapshot as the version it was taken at, so what
//! the transaction had replaced was removed and the reader lost the rows:
//! it does not see the versions that came after.

use spg_engine::{Engine, QueryResult, TxId};

/// How many rows, how many of them id 1, how many still `'old'`.
const SUMS: &str = "SELECT count(*), count(*) FILTER (WHERE id = 1), \
                    count(*) FILTER (WHERE name = 'old') FROM t";

fn text(r: QueryResult) -> String {
    let QueryResult::Rows { rows, .. } = r else {
        return String::new();
    };
    let row = |r: &spg_storage::Row| {
        let cells: Vec<String> = r
            .values
            .iter()
            .map(spg_engine::eval::value_to_text)
            .collect();
        cells.join(":")
    };
    rows.iter().map(row).collect::<Vec<_>>().join(",")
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

/// A transaction that writes the committed tables in place, as a server's.
fn begin(e: &mut Engine, level: &str) -> TxId {
    let tx = e.alloc_tx_id();
    run_in(e, tx, &format!("BEGIN {level}"));
    e.begin_row_redo(tx);
    tx
}

fn dead(e: &mut Engine) -> u64 {
    let s = e.enter_read();
    s.catalog().get("t").expect("t").dead_rows()
}

struct Three {
    a: Engine,
    b: Engine,
    c: Engine,
    /// A's transaction, which has replaced or removed most of `t`.
    writer: TxId,
}

fn three(rows: u32, writes: &[&str]) -> Three {
    let mut root = Engine::new();
    root.detach_world();
    let (mut a, b, mut c) = (root.connect(), root.connect(), root.connect());
    run(&mut c, "CREATE TABLE t (id int PRIMARY KEY, name text)");
    run(
        &mut c,
        &format!("INSERT INTO t SELECT g, 'old' FROM generate_series(1, {rows}) g"),
    );
    let writer = begin(&mut a, "");
    for sql in writes {
        run_in(&mut a, writer, sql);
    }
    Three { a, b, c, writer }
}

const SOME: &[&str] = &[
    "DELETE FROM t WHERE id = 1",
    "UPDATE t SET name = 'new' WHERE id BETWEEN 2 AND 200",
];

/// Once `tx` has ended nothing holds the dead versions any more.
fn ends_and_frees(s: &mut Three, tx: TxId) {
    assert!(dead(&mut s.c) > 0, "nothing was held to begin with");
    // a SERIALIZABLE one may be refused its COMMIT: t was written beside it
    run_in(&mut s.b, tx, "ROLLBACK");
    run(&mut s.c, "VACUUM t");
    assert_eq!(dead(&mut s.c), 0, "the ended transaction still holds");
}

fn manual_vacuum(level: &str) {
    let mut s = three(300, SOME);
    let tx = begin(&mut s.b, &format!("ISOLATION LEVEL {level}"));
    run_in(&mut s.a, s.writer, "COMMIT");
    run(&mut s.c, "VACUUM t");
    assert_eq!(run_in(&mut s.b, tx, SUMS), "300:1:300");
    ends_and_frees(&mut s, tx);
}

#[test]
fn a_vacuum_keeps_what_repeatable_read_sees() {
    manual_vacuum("REPEATABLE READ");
}

#[test]
fn a_vacuum_keeps_what_serializable_sees() {
    manual_vacuum("SERIALIZABLE");
}

fn background_vacuum(level: &str) {
    let mut s = three(1500, &["UPDATE t SET name = 'new'"]);
    let tx = begin(&mut s.b, &format!("ISOLATION LEVEL {level}"));
    run_in(&mut s.a, s.writer, "COMMIT");
    assert_eq!(s.c.enter_write().autovacuum_tick(), 1, "the tick took t on");
    assert_eq!(run_in(&mut s.b, tx, SUMS), "1500:1:1500");
    ends_and_frees(&mut s, tx);
}

#[test]
fn the_background_vacuum_keeps_what_repeatable_read_sees() {
    background_vacuum("REPEATABLE READ");
}

#[test]
fn the_background_vacuum_keeps_what_serializable_sees() {
    background_vacuum("SERIALIZABLE");
}

#[test]
fn a_vacuum_at_the_end_of_a_write_keeps_what_repeatable_read_sees() {
    let mut s = three(300, SOME);
    let tx = begin(&mut s.b, "ISOLATION LEVEL REPEATABLE READ");
    run_in(&mut s.a, s.writer, "COMMIT");
    let fired = "SELECT autovacuum_count FROM pg_stat_user_tables WHERE relname = 't'";
    assert_eq!(run(&mut s.c, fired), "0");
    for _ in 0..1000 {
        run(&mut s.c, "UPDATE t SET name = 'c' WHERE id = 250");
    }
    assert_ne!(run(&mut s.c, fired), "0", "no write vacuumed t");
    assert_eq!(run_in(&mut s.b, tx, SUMS), "300:1:300");
    ends_and_frees(&mut s, tx);
}

#[test]
fn a_vacuum_keeps_what_an_open_cursor_reads() {
    let mut s = three(300, SOME);
    let tx = begin(&mut s.b, "");
    run_in(&mut s.b, tx, "DECLARE cu CURSOR FOR SELECT id, name FROM t");
    let mut rows = vec![run_in(&mut s.b, tx, "FETCH 1 FROM cu")];
    run_in(&mut s.a, s.writer, "COMMIT");
    run(&mut s.c, "VACUUM t");
    let rest = run_in(&mut s.b, tx, "FETCH ALL FROM cu");
    rows.extend(rest.split(',').map(String::from));
    rows.sort_unstable();
    let mut all: Vec<String> = (1..=300).map(|i| format!("{i}:old")).collect();
    all.sort_unstable();
    assert_eq!(rows, all);
    ends_and_frees(&mut s, tx);
}

/// A VACUUM of the session that has the cursor open is refused in its block,
/// and removes nothing the cursor still reads.
#[test]
fn a_vacuum_beside_the_sessions_own_cursor_is_refused_and_keeps_its_rows() {
    let mut s = three(300, SOME);
    let tx = begin(&mut s.b, "");
    run_in(&mut s.b, tx, "DECLARE cu CURSOR FOR SELECT id, name FROM t");
    let first = run_in(&mut s.b, tx, "FETCH 1 FROM cu");
    run_in(&mut s.a, s.writer, "COMMIT");
    let held = dead(&mut s.b);
    for sql in ["VACUUM t", "VACUUM"] {
        run_in(&mut s.b, tx, "SAVEPOINT p");
        let refused = s.b.enter_write().execute_in(sql, tx).expect_err(sql);
        let told = refused.to_string();
        assert!(
            told.contains("VACUUM cannot run inside a transaction block"),
            "{told}"
        );
        run_in(&mut s.b, tx, "ROLLBACK TO p");
    }
    assert_eq!(dead(&mut s.b), held);
    let rest = run_in(&mut s.b, tx, "FETCH ALL FROM cu");
    let old = rest.split(',').filter(|r| r.ends_with(":old")).count();
    assert_eq!((first.ends_with(":old"), old), (true, 299));
    ends_and_frees(&mut s, tx);
}

#[test]
fn a_vacuum_keeps_what_a_level_set_after_begin_sees() {
    let mut s = three(300, SOME);
    let tx = begin(&mut s.b, "");
    run_in(
        &mut s.b,
        tx,
        "SET TRANSACTION ISOLATION LEVEL REPEATABLE READ",
    );
    run_in(&mut s.a, s.writer, "COMMIT");
    run(&mut s.c, "VACUUM t");
    assert_eq!(run_in(&mut s.b, tx, SUMS), "300:1:300");
    ends_and_frees(&mut s, tx);
}

/// No vacuum of any kind: C writes the same keys again and again, and each
/// write takes the dead versions out of its key's index entries.
fn index_prune(level: &str, writes: &[&str], reads: &[(&str, &str)]) {
    let mut s = three(300, SOME);
    s.c.set_autovacuum(false);
    let tx = begin(&mut s.b, &format!("ISOLATION LEVEL {level}"));
    run_in(&mut s.a, s.writer, "COMMIT");
    for _ in 0..40 {
        for sql in writes {
            run(&mut s.c, sql);
        }
    }
    for (sql, want) in reads {
        assert_eq!(run_in(&mut s.b, tx, sql), *want, "{sql}");
    }
    ends_and_frees(&mut s, tx);
}

#[test]
fn inserts_keep_the_index_entries_a_held_snapshot_reads_by() {
    for level in ["REPEATABLE READ", "SERIALIZABLE"] {
        index_prune(
            level,
            &[
                "INSERT INTO t VALUES (1, 'c')",
                "DELETE FROM t WHERE id = 1",
            ],
            &[("SELECT name FROM t WHERE id = 1", "old")],
        );
    }
}

#[test]
fn updates_keep_the_index_entries_a_held_snapshot_reads_by() {
    index_prune(
        "REPEATABLE READ",
        &["UPDATE t SET name = 'c' WHERE id = 2"],
        &[("SELECT name FROM t WHERE id = 2", "old")],
    );
}

#[test]
fn merges_keep_the_index_entries_a_held_snapshot_reads_by() {
    index_prune(
        "REPEATABLE READ",
        &[
            "MERGE INTO t USING (VALUES (2)) s (k) ON t.id = s.k WHEN MATCHED THEN UPDATE SET name = 'c'",
            "MERGE INTO t USING (VALUES (3)) s (k) ON t.id = s.k WHEN MATCHED THEN DELETE",
            "MERGE INTO t USING (VALUES (3)) s (k) ON t.id = s.k WHEN NOT MATCHED THEN INSERT VALUES (s.k, 'c')",
        ],
        &[
            ("SELECT name FROM t WHERE id = 2", "old"),
            ("SELECT name FROM t WHERE id = 3", "old"),
        ],
    );
}

/// One autocommit DO block fetches a row, writes every row of `t`, which
/// vacuums it at the block's end, and fetches the rest: the cursor reads by
/// its OPEN, and holds nothing once the block has closed it.
fn cursor_of_an_autocommit_block(write: &str) {
    let mut e = Engine::new();
    run(&mut e, "CREATE TABLE t (id int PRIMARY KEY, name text)");
    run(&mut e, "CREATE TABLE seen (n int)");
    run(
        &mut e,
        "INSERT INTO t SELECT g, 'old' FROM generate_series(1, 1500) g",
    );
    run(
        &mut e,
        &format!(
            "DO $$ DECLARE cu refcursor; r record; n int := 0; \
             BEGIN OPEN cu FOR SELECT id, name FROM t; FETCH cu INTO r; {write}; \
             LOOP FETCH cu INTO r; EXIT WHEN NOT FOUND; \
             IF r.name = 'old' THEN n := n + 1; END IF; END LOOP; \
             INSERT INTO seen VALUES (n); END $$"
        ),
    );
    let fired = "SELECT autovacuum_count FROM pg_stat_user_tables WHERE relname = 't'";
    assert_eq!(run(&mut e, fired), "1", "the write did not vacuum t");
    assert_eq!(run(&mut e, "SELECT n FROM seen"), "1499");
    assert_eq!(dead(&mut e), 0, "the closed cursor still holds");
}

#[test]
fn a_vacuum_after_an_update_keeps_what_the_blocks_cursor_reads() {
    cursor_of_an_autocommit_block("UPDATE t SET name = 'new'");
}

#[test]
fn a_vacuum_after_a_delete_keeps_what_the_blocks_cursor_reads() {
    cursor_of_an_autocommit_block("DELETE FROM t");
}
