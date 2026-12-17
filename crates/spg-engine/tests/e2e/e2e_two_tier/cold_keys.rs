//! 9.2.0 — a row frozen through any index, of a table with any key, is
//! found by UPDATE, DELETE and the primary key's check. The counts and
//! errors are PostgreSQL 18.6's for the same rows, all of them hot.

use spg_engine::{Engine, QueryResult};

fn run(e: &mut Engine, sql: &str) -> Result<String, String> {
    match e.execute(sql) {
        Ok(QueryResult::Rows { rows, .. }) => {
            let cell = |v: &spg_storage::Value<'_>| spg_engine::eval::value_to_text(v);
            let row =
                |r: &spg_storage::Row<'_>| r.values.iter().map(cell).collect::<Vec<_>>().join("|");
            Ok(rows.iter().map(row).collect::<Vec<_>>().join(" "))
        }
        Ok(QueryResult::CommandOk { affected, .. }) => Ok(affected.to_string()),
        Ok(other) => panic!("{sql}: {other:?}"),
        Err(e) => Err(e.to_string()),
    }
}

fn ok(e: &mut Engine, sql: &str) -> String {
    run(e, sql).unwrap_or_else(|err| panic!("{sql}: {err}"))
}

fn duplicate(e: &mut Engine, sql: &str) {
    let err = run(e, sql).expect_err(sql);
    assert!(err.contains("duplicate key"), "{sql}: {err}");
}

/// `table`, made by `setup`, with its oldest rows frozen through `index`,
/// `n` at a time, `times` times.
fn frozen(setup: &[&str], table: &str, index: &str, n: usize, times: usize) -> Engine {
    let mut e = Engine::new();
    for sql in setup {
        ok(&mut e, sql);
    }
    for _ in 0..times {
        e.freeze_oldest_to_cold(table, index, n).unwrap();
    }
    e
}

const U: &[&str] = &[
    "CREATE TABLE u (id uuid PRIMARY KEY, seq int, v int)",
    "CREATE INDEX u_seq ON u (seq)",
    "INSERT INTO u VALUES ('00000000-0000-0000-0000-000000000001', 5, 0), \
     ('00000000-0000-0000-0000-000000000002', 5, 0), \
     ('00000000-0000-0000-0000-000000000003', 6, 0)",
];
const ROWS_U: &str = "SELECT string_agg(right(id::text, 1) || ':' || v, ' ' ORDER BY id) FROM u";

#[test]
fn a_uuid_key_frozen_by_another_column() {
    let mut e = frozen(U, "u", "u_seq", 1, 2);
    duplicate(
        &mut e,
        "INSERT INTO u VALUES ('00000000-0000-0000-0000-000000000001', 9, 9)",
    );
    duplicate(
        &mut e,
        "UPDATE u SET id = '00000000-0000-0000-0000-000000000002' WHERE seq = 6",
    );
    assert_eq!(ok(&mut e, "UPDATE u SET v = 1 WHERE seq = 5"), "2");
    assert_eq!(ok(&mut e, ROWS_U), "1:1 2:1 3:0");
    assert_eq!(ok(&mut e, "UPDATE u SET v = v + 1"), "3");
    let gone = "DELETE FROM u WHERE id = '00000000-0000-0000-0000-000000000002'";
    assert_eq!(ok(&mut e, gone), "1");
    assert_eq!(ok(&mut e, ROWS_U), "1:2 3:1");
}

/// Two cold rows filed under one key are both made hot by a write to one.
#[test]
fn every_row_under_a_cold_key_is_kept() {
    let mut e = frozen(U, "u", "u_seq", 1, 2);
    let one = "UPDATE u SET v = 7 WHERE id = '00000000-0000-0000-0000-000000000001'";
    assert_eq!(ok(&mut e, one), "1");
    assert_eq!(ok(&mut e, ROWS_U), "1:7 2:0 3:0");
}

#[test]
fn a_composite_key_frozen_by_one_of_its_columns() {
    let setup = [
        "CREATE TABLE m (a int, b int, c int, PRIMARY KEY (a, b))",
        "CREATE INDEX m_b ON m (b)",
        "INSERT INTO m VALUES (1, 1, 5), (1, 2, 6), (2, 1, 7)",
    ];
    let mut e = frozen(&setup, "m", "m_b", 2, 1);
    duplicate(&mut e, "INSERT INTO m VALUES (1, 1, 9)");
    assert_eq!(ok(&mut e, "INSERT INTO m VALUES (1, 3, 9)"), "1");
    assert_eq!(ok(&mut e, "UPDATE m SET c = c + 1"), "4");
    assert_eq!(ok(&mut e, "DELETE FROM m WHERE a = 1"), "3");
    assert_eq!(ok(&mut e, "SELECT a, b, c FROM m"), "2|1|8");
}

#[test]
fn a_table_without_a_primary_key() {
    let setup = [
        "CREATE TABLE n (k int, v text)",
        "CREATE INDEX n_k ON n (k)",
        "INSERT INTO n VALUES (1, 'a'), (2, 'b'), (3, 'c')",
    ];
    let mut e = frozen(&setup, "n", "n_k", 2, 1);
    assert_eq!(ok(&mut e, "UPDATE n SET v = 'u'"), "3");
    assert_eq!(ok(&mut e, "DELETE FROM n WHERE v = 'u' AND k < 3"), "2");
    assert_eq!(ok(&mut e, "SELECT k, v FROM n"), "3|u");
}

const D: &[&str] = &[
    "CREATE TABLE d (id int PRIMARY KEY DEFERRABLE INITIALLY DEFERRED, v text)",
    "INSERT INTO d VALUES (1, 'a'), (2, 'b'), (3, 'c')",
];

/// A deferred primary key is checked against the cold rows at COMMIT and
/// at `SET CONSTRAINTS … IMMEDIATE`, and not before.
#[test]
fn a_deferred_key_is_checked_against_cold_rows_when_it_is_checked() {
    let mut e = frozen(D, "d", "d_pkey", 2, 1);
    for sql in [
        "BEGIN",
        "INSERT INTO d VALUES (1, 'new')",
        "UPDATE d SET id = 9 WHERE v = 'new'",
        "DELETE FROM d WHERE id = 2",
        "INSERT INTO d VALUES (2, 'two')",
        "COMMIT",
    ] {
        ok(&mut e, sql);
    }
    ok(&mut e, "BEGIN");
    ok(&mut e, "INSERT INTO d VALUES (1, 'dup')");
    duplicate(&mut e, "COMMIT");
    ok(&mut e, "BEGIN");
    ok(&mut e, "UPDATE d SET id = 1 WHERE id = 3");
    duplicate(&mut e, "SET CONSTRAINTS ALL IMMEDIATE");
    ok(&mut e, "ROLLBACK");
    let rows = "SELECT string_agg(id || ':' || v, ' ' ORDER BY id) FROM d";
    assert_eq!(ok(&mut e, rows), "1:a 2:two 3:c 9:new");
}

/// A deferrable key checked at once refuses a cold row's key at once.
#[test]
fn a_deferrable_key_checked_now_refuses_a_cold_key() {
    let setup = [
        "CREATE TABLE d (id int PRIMARY KEY DEFERRABLE, v text)",
        "INSERT INTO d VALUES (1, 'a'), (2, 'b'), (3, 'c')",
    ];
    let mut e = frozen(&setup, "d", "d_pkey", 2, 1);
    duplicate(&mut e, "INSERT INTO d VALUES (1, 'new')");
    duplicate(&mut e, "UPDATE d SET id = 2 WHERE id = 3");
}

/// A freeze waits for open transactions: one that wrote a row the freeze
/// would move, or that works on a copy of the table, would lose it.
#[test]
fn a_freeze_is_refused_while_a_transaction_is_open() {
    let setup = [
        "CREATE TABLE t (id int PRIMARY KEY, v text)",
        "INSERT INTO t VALUES (1, 'a'), (2, 'b'), (3, 'c'), (4, 'd')",
    ];
    let mut e = frozen(&setup, "t", "t_pkey", 0, 0);
    let tx = e.alloc_tx_id();
    for sql in [
        "BEGIN",
        "UPDATE t SET v = 'A' WHERE id = 1",
        "DELETE FROM t WHERE id = 2",
        "CREATE TABLE x (id int PRIMARY KEY)",
        "INSERT INTO x VALUES (9)",
    ] {
        e.execute_in(sql, tx).unwrap();
    }
    assert!(e.freeze_oldest_to_cold("t", "t_pkey", 2).is_err());
    e.execute_in("COMMIT", tx).unwrap();
    let rows = "SELECT string_agg(id || ':' || v, ' ' ORDER BY id) FROM t";
    assert_eq!(ok(&mut e, rows), "1:A 3:c 4:d");
    assert_eq!(ok(&mut e, "SELECT id FROM x"), "9");
}

/// Compaction keeps the rows a promotion, a TRUNCATE and a rolled back
/// transaction left.
#[test]
fn compaction_after_a_promotion_a_truncate_and_a_rollback() {
    let setup = [
        "CREATE TABLE t (id int PRIMARY KEY, v text)",
        "INSERT INTO t SELECT g, 'r' || g FROM generate_series(1, 8) g",
        "CREATE TABLE w (id int PRIMARY KEY)",
        "INSERT INTO w VALUES (1), (2), (3)",
    ];
    let mut e = frozen(&setup, "t", "t_pkey", 2, 3);
    e.freeze_oldest_to_cold("w", "w_pkey", 2).unwrap();
    for sql in [
        "UPDATE t SET v = 'A' WHERE id = 1",
        "BEGIN",
        "DELETE FROM t WHERE id = 3",
        "UPDATE t SET v = 'E' WHERE id = 5",
        "ROLLBACK",
        "TRUNCATE w",
        "INSERT INTO w VALUES (9)",
    ] {
        ok(&mut e, sql);
    }
    let rows = "SELECT (SELECT string_agg(id || ':' || v, ' ' ORDER BY id) FROM t), \
                (SELECT string_agg(id::text, ' ' ORDER BY id) FROM w)";
    let before = ok(&mut e, rows);
    assert_eq!(before, "1:A 2:r2 3:r3 4:r4 5:r5 6:r6 7:r7 8:r8|9");
    ok(&mut e, "COMPACT COLD SEGMENTS");
    assert_eq!(ok(&mut e, rows), before);
    assert_eq!(ok(&mut e, "UPDATE t SET v = 'x' WHERE id IN (2, 5)"), "2");
    assert_eq!(ok(&mut e, "SELECT count(*) FROM t"), "8");
}

/// Compaction is refused while another connection's transaction is open:
/// that one repeats its delete or promotion of a cold row at COMMIT by the
/// row's segment, which a merge renumbers.
#[test]
fn compaction_is_refused_while_a_transaction_is_open() {
    let setup = [
        "CREATE TABLE t (id int PRIMARY KEY, v text)",
        "INSERT INTO t SELECT g, 'r' || g FROM generate_series(1, 6) g",
    ];
    let rows = "SELECT string_agg(id || ':' || v, ' ' ORDER BY id) FROM t";
    for (write, want) in [
        ("DELETE FROM t WHERE id = 2", "1:r1 3:r3 4:r4 5:r5 6:r6"),
        (
            "UPDATE t SET v = 'X' WHERE id = 2",
            "1:r1 2:X 3:r3 4:r4 5:r5 6:r6",
        ),
    ] {
        let mut e = frozen(&setup, "t", "t_pkey", 1, 3);
        let a = e.alloc_tx_id();
        e.execute_in("BEGIN", a).unwrap();
        assert_eq!(e.execute_in(write, a).map(|_| ()), Ok(()), "{write}");
        let err = run(&mut e, "COMPACT COLD SEGMENTS").expect_err(write);
        assert!(err.contains("a transaction is open"), "{write}: {err}");
        e.execute_in("COMMIT", a).unwrap();
        assert_eq!(ok(&mut e, rows), want, "{write}");
        ok(&mut e, "COMPACT COLD SEGMENTS");
        assert_eq!(ok(&mut e, rows), want, "{write} compacted");
    }
}
