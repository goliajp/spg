//! 9.2.0 — a locking clause over a join, a derived table or a view, or in
//! a CTE or a correlated subquery, takes its locks.
//!
//! Over a join or a derived table SPG took no lock at all and said so in a
//! NOTICE; over a view, in a CTE or beside a join it took none and said
//! nothing. Another transaction's `FOR UPDATE NOWAIT`
//! on the rows went through where PostgreSQL 18.6 answers 55P03, and SKIP
//! LOCKED returned rows another transaction held. Answers measured on
//! PostgreSQL 18.6 with two sessions.

use crate::e2e_engine_handles_920::{cells, root, write, write_in};
use spg_engine::{Engine, QueryResult};

fn setup(r: &mut Engine) -> (Engine, Engine) {
    let mut a = r.connect();
    let b = r.connect();
    write(
        &mut a,
        "CREATE TABLE lk (id int PRIMARY KEY, taken bool DEFAULT false)",
    );
    write(&mut a, "INSERT INTO lk (id) VALUES (1), (2), (3)");
    write(&mut a, "CREATE TABLE lj (id int, k int)");
    write(&mut a, "INSERT INTO lj VALUES (1, 1), (2, 2)");
    (a, b)
}

/// b's answer to `sql` in a transaction of its own, while a holds what
/// `hold` locked in its open transaction.
fn contend(hold: &str, sql: &str) -> String {
    let mut r = root();
    let (mut a, mut b) = setup(&mut r);
    let ta = a.alloc_tx_id();
    write_in(&mut a, ta, "BEGIN").unwrap();
    write_in(&mut a, ta, hold).unwrap_or_else(|e| panic!("{hold}: {e:?}"));
    let tb = b.alloc_tx_id();
    write_in(&mut b, tb, "BEGIN").unwrap();
    let got = match write_in(&mut b, tb, sql) {
        Ok(QueryResult::Rows { rows, .. }) => rows
            .iter()
            .map(|r| spg_engine::eval::value_to_text(&r.values[0]))
            .collect::<Vec<_>>()
            .join(","),
        Ok(other) => format!("{other:?}"),
        Err(e) => spg_engine::sqlstate::error_to_wire(&e).0.to_string(),
    };
    write_in(&mut b, tb, "ROLLBACK").unwrap();
    write_in(&mut a, ta, "ROLLBACK").unwrap();
    got
}

const NOWAIT_LK1: &str = "SELECT id FROM lk WHERE id = 1 FOR UPDATE NOWAIT";
const NOWAIT_LK2: &str = "SELECT id FROM lk WHERE id = 2 FOR UPDATE NOWAIT";
const HOLD_LK1: &str = "SELECT id FROM lk WHERE id = 1 FOR UPDATE";

#[test]
fn a_join_locks_the_rows_it_returns() {
    assert_eq!(
        contend(
            "SELECT lk.id FROM lk JOIN lj ON lj.k = lk.id WHERE lk.id = 1 FOR UPDATE",
            NOWAIT_LK1
        ),
        "55P03"
    );
    // Only the relations OF names.
    let of_lj = "SELECT lk.id FROM lk JOIN lj ON lj.k = lk.id WHERE lk.id = 1 FOR UPDATE OF lj";
    assert_eq!(contend(of_lj, NOWAIT_LK1), "1");
    assert_eq!(
        contend(of_lj, "SELECT k FROM lj WHERE k = 1 FOR UPDATE NOWAIT"),
        "55P03"
    );
    // ORDER BY may name an output column by alias or position.
    for order in ["n DESC", "1 DESC"] {
        let top = format!(
            "SELECT lk.id AS n FROM lk JOIN lj ON lj.k = lk.id ORDER BY {order} LIMIT 1 FOR UPDATE"
        );
        assert_eq!(contend(&top, NOWAIT_LK2), "55P03", "{top}");
        assert_eq!(contend(&top, NOWAIT_LK1), "1", "{top}");
    }
    // SKIP LOCKED leaves out the tuples made of a held row.
    assert_eq!(
        contend(
            HOLD_LK1,
            "SELECT lk.id FROM lk JOIN lj ON lj.k = lk.id ORDER BY lk.id FOR UPDATE SKIP LOCKED"
        ),
        "2"
    );
}

#[test]
fn a_join_refuses_what_postgresql_refuses() {
    let mut r = root();
    let (mut a, _) = setup(&mut r);
    let err = |a: &mut Engine, sql: &str| {
        let e = a.enter_write().execute(sql).expect_err(sql);
        let (code, msg) = spg_engine::sqlstate::error_to_wire(&e);
        format!("{code} {msg}")
    };
    assert_eq!(
        err(
            &mut a,
            "SELECT lk.id FROM lk JOIN lj ON lj.k = lk.id FOR UPDATE OF zz"
        ),
        "42P01 relation \"zz\" in FOR UPDATE clause not found in FROM clause"
    );
    assert_eq!(
        err(
            &mut a,
            "SELECT lk.id FROM lk LEFT JOIN lj ON lj.k = lk.id FOR UPDATE"
        ),
        "0A000 FOR UPDATE cannot be applied to the nullable side of an outer join"
    );
    assert_eq!(
        err(
            &mut a,
            "SELECT lk.id FROM lk RIGHT JOIN lj ON lj.k = lk.id FOR SHARE OF lk"
        ),
        "0A000 FOR SHARE cannot be applied to the nullable side of an outer join"
    );
    assert_eq!(
        cells(
            &mut a,
            "SELECT lk.id FROM lk LEFT JOIN lj ON lj.k = lk.id WHERE lk.id = 1 FOR UPDATE OF lk"
        ),
        "1"
    );
}

#[test]
fn a_cte_locks_the_rows_its_body_returns() {
    assert_eq!(
        contend(
            "WITH c AS (SELECT id FROM lk WHERE id = 1 FOR UPDATE) SELECT * FROM c",
            NOWAIT_LK1
        ),
        "55P03"
    );
    assert_eq!(
        contend(
            HOLD_LK1,
            "WITH c AS (SELECT id FROM lk ORDER BY id LIMIT 1 FOR UPDATE SKIP LOCKED) SELECT * FROM c"
        ),
        "2"
    );
}

#[test]
fn a_derived_table_or_a_view_locks_what_postgresql_locks() {
    // Merged into the query: only the rows it returns.
    let merged = "SELECT * FROM (SELECT * FROM lk) s WHERE id = 1 FOR UPDATE";
    assert_eq!(contend(merged, NOWAIT_LK1), "55P03");
    assert_eq!(contend(merged, NOWAIT_LK2), "2");
    // With LIMIT it cannot be merged: every row it returns.
    let whole = "SELECT * FROM (SELECT * FROM lk ORDER BY id LIMIT 2) s WHERE id = 1 FOR UPDATE";
    assert_eq!(contend(whole, NOWAIT_LK2), "55P03");
    assert_eq!(
        contend(
            "SELECT * FROM (SELECT * FROM (SELECT * FROM lk ORDER BY id LIMIT 2) a) b WHERE id = 1 FOR UPDATE",
            NOWAIT_LK2
        ),
        "55P03"
    );
    // Beside a join, down to the table it reads.
    assert_eq!(
        contend(
            "SELECT lk.id FROM lk JOIN (SELECT * FROM lj) s ON s.k = lk.id WHERE lk.id = 1 FOR UPDATE",
            "SELECT k FROM lj WHERE k = 1 FOR UPDATE NOWAIT"
        ),
        "55P03"
    );
    assert_eq!(
        contend(
            "SELECT * FROM (SELECT * FROM lk) s ORDER BY id LIMIT 1 FOR UPDATE SKIP LOCKED",
            NOWAIT_LK1
        ),
        "55P03"
    );
    assert_eq!(
        contend(
            HOLD_LK1,
            "SELECT * FROM (SELECT * FROM lk) s ORDER BY id LIMIT 1 FOR UPDATE SKIP LOCKED"
        ),
        "2"
    );
}

#[test]
fn a_view_locks_the_rows_of_its_tables() {
    let mut r = root();
    let (mut a, mut b) = setup(&mut r);
    write(&mut a, "CREATE VIEW lv AS SELECT * FROM lk");
    let ta = a.alloc_tx_id();
    write_in(&mut a, ta, "BEGIN").unwrap();
    write_in(&mut a, ta, "SELECT * FROM lv WHERE id = 1 FOR UPDATE").unwrap();
    let tb = b.alloc_tx_id();
    write_in(&mut b, tb, "BEGIN").unwrap();
    let answer = |b: &mut Engine, sql: &str| match write_in(b, tb, sql) {
        Ok(_) => "ok".to_string(),
        Err(e) => spg_engine::sqlstate::error_to_wire(&e).0.to_string(),
    };
    assert_eq!(answer(&mut b, NOWAIT_LK1), "55P03");
    write_in(&mut b, tb, "ROLLBACK").unwrap();
    let tb = b.alloc_tx_id();
    write_in(&mut b, tb, "BEGIN").unwrap();
    assert_eq!(answer(&mut b, NOWAIT_LK2), "ok");
    write_in(&mut b, tb, "ROLLBACK").unwrap();
    write_in(&mut a, ta, "ROLLBACK").unwrap();
}

#[test]
fn a_derived_table_that_locks_locks_what_postgresql_locks() {
    // The enclosing WHERE's conditions on it are pushed in; its LIMIT is not.
    let pushed = "SELECT * FROM (SELECT * FROM lk FOR UPDATE) s WHERE id = 1";
    assert_eq!(contend(pushed, NOWAIT_LK1), "55P03");
    assert_eq!(contend(pushed, NOWAIT_LK2), "2");
    assert_eq!(
        contend(
            "SELECT * FROM (SELECT * FROM lk FOR UPDATE) s ORDER BY id LIMIT 1",
            NOWAIT_LK2
        ),
        "55P03"
    );
    // Beside a join, a constant reaches it through `=`.
    let joined =
        "SELECT lk.id FROM lk JOIN (SELECT * FROM lj FOR UPDATE) s ON s.k = lk.id WHERE lk.id = 1";
    assert_eq!(
        contend(joined, "SELECT k FROM lj WHERE k = 1 FOR UPDATE NOWAIT"),
        "55P03"
    );
    assert_eq!(
        contend(joined, "SELECT k FROM lj WHERE k = 2 FOR UPDATE NOWAIT"),
        "2"
    );
    assert_eq!(contend(joined, NOWAIT_LK1), "1");
}

#[test]
fn a_correlated_subquery_locks_the_rows_each_run_returns() {
    let in_where = "SELECT lj.k FROM lj WHERE lj.k = 1 AND EXISTS (SELECT 1 FROM lk WHERE lk.id = lj.k FOR UPDATE)";
    assert_eq!(contend(in_where, NOWAIT_LK1), "55P03");
    assert_eq!(contend(in_where, NOWAIT_LK2), "2");
    let in_list = "SELECT lj.k, (SELECT id FROM lk WHERE lk.id = lj.k FOR UPDATE) FROM lj ORDER BY lj.k LIMIT 1";
    assert_eq!(contend(in_list, NOWAIT_LK1), "55P03");
    assert_eq!(contend(in_list, NOWAIT_LK2), "2");
    // Its own ORDER BY may name its output column by position or alias.
    for order in ["1", "n"] {
        let ordered = format!(
            "SELECT lj.k, (SELECT -id AS n FROM lk WHERE lk.id >= lj.k ORDER BY {order} LIMIT 1 FOR UPDATE) FROM lj WHERE lj.k = 1"
        );
        assert_eq!(
            contend(&ordered, "SELECT id FROM lk WHERE id = 3 FOR UPDATE NOWAIT"),
            "55P03",
            "{ordered}"
        );
        assert_eq!(contend(&ordered, NOWAIT_LK1), "1", "{ordered}");
    }
}

#[test]
fn taking_the_locks_runs_the_select_list_once() {
    let mut r = root();
    let (mut a, _) = setup(&mut r);
    write(&mut a, "CREATE SEQUENCE sq");
    assert_eq!(
        cells_w(
            &mut a,
            "SELECT nextval('sq'), lk.id FROM lk JOIN lj ON lj.k = lk.id ORDER BY lk.id FOR UPDATE"
        ),
        "1:1,2:2"
    );
    assert_eq!(
        cells_w(
            &mut a,
            "SELECT nextval('sq'), (SELECT id FROM lk WHERE lk.id = lj.k FOR UPDATE) FROM lj ORDER BY lj.k"
        ),
        "3:1,4:2"
    );
    assert_eq!(cells_w(&mut a, "SELECT last_value FROM sq"), "4");
}

fn cells_w(e: &mut Engine, sql: &str) -> String {
    match e.enter_write().execute(sql) {
        Ok(QueryResult::Rows { rows, .. }) => rows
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

#[test]
fn a_lock_reaching_a_derived_table_is_refused_as_postgresql_refuses() {
    let mut r = root();
    let (mut a, _) = setup(&mut r);
    write(&mut a, "CREATE VIEW lc AS SELECT count(*) FROM lk");
    let err = |a: &mut Engine, sql: &str| {
        let e = a.enter_write().execute(sql).expect_err(sql);
        spg_engine::sqlstate::error_to_wire(&e).1
    };
    for (sql, want) in [
        (
            "SELECT * FROM (SELECT count(*) FROM lk) s FOR UPDATE",
            "FOR UPDATE is not allowed with aggregate functions",
        ),
        (
            "SELECT * FROM (SELECT id FROM lk GROUP BY id) s FOR KEY SHARE",
            "FOR KEY SHARE is not allowed with GROUP BY clause",
        ),
        (
            "SELECT * FROM (SELECT id, row_number() OVER () FROM lk) s FOR UPDATE",
            "FOR UPDATE is not allowed with window functions",
        ),
        (
            "SELECT * FROM (SELECT generate_series(1, 2) AS g) s FOR UPDATE",
            "FOR UPDATE is not allowed with set-returning functions in the target list",
        ),
        (
            "SELECT * FROM lc FOR UPDATE",
            "FOR UPDATE is not allowed with aggregate functions",
        ),
        (
            "SELECT * FROM lk LEFT JOIN (SELECT * FROM lj) s ON s.k = lk.id FOR UPDATE",
            "FOR UPDATE cannot be applied to the nullable side of an outer join",
        ),
    ] {
        assert_eq!(err(&mut a, sql), want, "{sql}");
    }
    // Functions and VALUES have no rows to lock, and no word is said.
    assert_eq!(
        cells(&mut a, "SELECT * FROM generate_series(1, 2) g FOR UPDATE"),
        "1,2"
    );
    let _ = a.take_notices();
    assert_eq!(
        cells(&mut a, "SELECT * FROM (VALUES (1)) v(x) FOR UPDATE"),
        "1"
    );
    assert!(a.take_notices().is_empty());
}

/// The rows a correlated locking subquery runs for follow where it sits.
#[test]
fn a_correlated_subquery_runs_where_postgresql_runs_it() {
    for (sql, locked, free) in [
        (
            "DELETE FROM lj WHERE lj.k = 1 AND EXISTS (SELECT 1 FROM lk WHERE lk.id = lj.k FOR UPDATE)",
            NOWAIT_LK1,
            NOWAIT_LK2,
        ),
        (
            "UPDATE lj SET id = id + 10 WHERE lj.k = 2 AND lj.k = (SELECT id FROM lk WHERE lk.id = lj.k FOR UPDATE)",
            NOWAIT_LK2,
            NOWAIT_LK1,
        ),
        (
            "UPDATE lj SET id = (SELECT id FROM lk WHERE lk.id = lj.k FOR UPDATE) WHERE lj.k = 1",
            NOWAIT_LK1,
            NOWAIT_LK2,
        ),
        (
            "SELECT lj.k FROM lj JOIN lk ON lk.id = lj.k AND EXISTS (SELECT 1 FROM lk k2 WHERE k2.id = lj.k FOR UPDATE) WHERE lj.k = 1",
            NOWAIT_LK1,
            NOWAIT_LK2,
        ),
        (
            "SELECT * FROM (SELECT lj.k, (SELECT id FROM lk WHERE lk.id = lj.k FOR UPDATE) AS x FROM lj) s WHERE s.k = 1",
            NOWAIT_LK1,
            NOWAIT_LK2,
        ),
    ] {
        assert_eq!(contend(sql, locked), "55P03", "{sql}");
        assert_ne!(contend(sql, free), "55P03", "{sql}");
    }
    // Every group, every sorted row, every row a CTE reads.
    for sql in [
        "SELECT lj.k FROM lj GROUP BY lj.k HAVING EXISTS (SELECT 1 FROM lk WHERE lk.id = lj.k FOR UPDATE)",
        "SELECT lj.k FROM lj ORDER BY (SELECT id FROM lk WHERE lk.id = lj.k FOR UPDATE) LIMIT 1",
        "WITH c AS (SELECT lj.k FROM lj WHERE EXISTS (SELECT 1 FROM lk WHERE lk.id = lj.k FOR UPDATE)) SELECT * FROM c WHERE k = 1",
    ] {
        assert_eq!(contend(sql, NOWAIT_LK2), "55P03", "{sql}");
    }
}

#[test]
fn a_locking_arm_of_a_set_operation_is_refused() {
    let mut r = root();
    let (mut a, _) = setup(&mut r);
    for sql in [
        "(SELECT id FROM lk WHERE id = 1 FOR UPDATE) UNION ALL (SELECT k FROM lj)",
        "SELECT k FROM lj UNION ALL (SELECT id FROM lk FOR SHARE)",
        "(SELECT id FROM lk ORDER BY id LIMIT 1 FOR UPDATE) UNION ALL (SELECT k FROM lj)",
    ] {
        let e = a.enter_write().execute(sql).expect_err(sql);
        let (code, msg) = spg_engine::sqlstate::error_to_wire(&e);
        assert_eq!(code, "0A000", "{sql}");
        assert!(
            msg.ends_with("is not allowed with UNION/INTERSECT/EXCEPT"),
            "{sql}: {msg}"
        );
    }
    // A group standing alone locks what it returns.
    assert_eq!(
        contend("(SELECT id FROM lk WHERE id = 1 FOR UPDATE)", NOWAIT_LK1),
        "55P03"
    );
}

/// MERGE reads as a join of source and target: a USING subquery that locks
/// locks what a derived table there would, and a WHEN clause's subquery
/// runs for the rows that clause is about.
#[test]
fn a_merge_locks_what_postgresql_locks() {
    let lk = |n: u8| format!("SELECT id FROM lk WHERE id = {n} FOR UPDATE NOWAIT");
    for (sql, locked) in [
        (
            "MERGE INTO lj USING (SELECT id FROM lk WHERE id <= 2 FOR UPDATE) s ON lj.id = s.id \
             WHEN MATCHED THEN UPDATE SET k = 9 WHEN NOT MATCHED THEN INSERT VALUES (s.id, 0)",
            [true, true, false],
        ),
        (
            "MERGE INTO lj USING (SELECT id FROM lk FOR UPDATE) s ON lj.id = s.id AND s.id = 1 \
             WHEN MATCHED THEN UPDATE SET k = 9",
            [true, false, false],
        ),
        // A NOT MATCHED clause keeps every source row, so ON narrows none.
        (
            "MERGE INTO lj USING (SELECT id FROM lk FOR UPDATE) s ON lj.id = s.id AND s.id = 1 \
             WHEN MATCHED THEN UPDATE SET k = 9 WHEN NOT MATCHED THEN INSERT VALUES (s.id, 0)",
            [true, true, true],
        ),
        (
            "MERGE INTO lj USING lk s ON lj.id = s.id WHEN MATCHED AND \
             EXISTS (SELECT 1 FROM lk k WHERE k.id = s.id FOR UPDATE) THEN UPDATE SET k = 9",
            [true, true, false],
        ),
        (
            "MERGE INTO lj USING lk s ON lj.id = s.id WHEN NOT MATCHED AND \
             EXISTS (SELECT 1 FROM lk k WHERE k.id = s.id FOR UPDATE) THEN INSERT VALUES (s.id, 3)",
            [false, false, true],
        ),
    ] {
        for (n, held) in (1..=3).zip(locked) {
            let got = contend(sql, &lk(n));
            assert_eq!(got == "55P03", held, "row {n}: {sql} -> {got}");
        }
    }
}

/// Through however many subqueries enclose it, a correlated locking
/// subquery runs for the rows each level evaluates it on.
#[test]
fn a_locking_subquery_two_levels_down_locks() {
    for (sql, locked) in [
        (
            "SELECT lj.k FROM lj WHERE lj.k = 1 AND EXISTS (SELECT 1 FROM lj m WHERE m.id = lj.id \
             AND m.k = (SELECT id FROM lk WHERE lk.id = m.k FOR UPDATE))",
            [true, false, false],
        ),
        (
            "SELECT * FROM lj WHERE lj.k IN (SELECT m.k FROM lj m WHERE EXISTS \
             (SELECT 1 FROM lk WHERE lk.id = m.k AND lk.id = 2 FOR UPDATE))",
            [false, true, false],
        ),
        (
            "SELECT lj.k, (SELECT count(*) FROM lj m WHERE m.k = lj.k AND EXISTS \
             (SELECT 1 FROM lk WHERE lk.id = m.k FOR UPDATE)) FROM lj WHERE lj.k = 2",
            [false, true, false],
        ),
        (
            "SELECT (SELECT (SELECT id FROM lk WHERE id = 3 FOR UPDATE))",
            [false, false, true],
        ),
    ] {
        for (n, held) in (1..=3).zip(locked) {
            let got = contend(
                sql,
                &format!("SELECT id FROM lk WHERE id = {n} FOR UPDATE NOWAIT"),
            );
            assert_eq!(got == "55P03", held, "row {n}: {sql} -> {got}");
        }
    }
}
