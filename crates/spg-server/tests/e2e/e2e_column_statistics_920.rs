//! 9.2.0 — `ALTER COLUMN … SET STATISTICS` keeps the column's target, shown
//! in `pg_attribute.attstattarget` and kept across a restart: `-1` and
//! `DEFAULT` clear it, below -1 is refused, above 10000 is lowered with a
//! warning. It was accepted and dropped. `ADD VALUE IF NOT EXISTS` over a
//! label the type has says so. Expected values are PostgreSQL 18.6's.

use crate::e2e_drop_column_920::{across_restarts, err, one, start};
use crate::e2e_error_position_900::{field, query};
use crate::e2e_table_locks_920::{connect, ok, spawn, unique_dir};

fn notices(s: &mut std::net::TcpStream, sql: &str) -> Vec<(String, String)> {
    query(s, sql)
        .iter()
        .filter(|m| m.ty == b'N')
        .map(|m| {
            let get = |c| field(&m.body, c).unwrap_or_default();
            (get(b'C'), get(b'M'))
        })
        .collect()
}

const TARGETS: &str = "SELECT string_agg(attname || ':' || coalesce(attstattarget::text, '-'), \
                       ' ' ORDER BY attnum) FROM pg_attribute \
                       WHERE attrelid = 'cv'::regclass AND attnum > 0";

#[test]
fn a_columns_statistics_target_is_kept() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    ok(&mut s, "CREATE TABLE cv (a int, b int, c int)");
    assert_eq!(
        notices(&mut s, "ALTER TABLE cv ALTER a SET STATISTICS 20000"),
        [("22023".into(), "lowering statistics target to 10000".into())]
    );
    ok(&mut s, "ALTER TABLE cv ALTER b SET STATISTICS 500");
    ok(
        &mut s,
        "ALTER TABLE cv ALTER c SET STATISTICS 7, ALTER c SET STATISTICS DEFAULT",
    );
    assert_eq!(one(&mut s, TARGETS), "a:10000 b:500 c:-");
    assert_eq!(
        err(&mut s, "ALTER TABLE cv ALTER a SET STATISTICS -5"),
        "22023 statistics target -5 is too low"
    );
    ok(&mut s, "CREATE TABLE cvc () INHERITS (cv)");
    let _ = s;
    child = across_restarts(&dir, child, |s| {
        assert_eq!(one(s, TARGETS), "a:10000 b:500 c:-");
        assert_eq!(
            one(
                s,
                "SELECT count(attstattarget) FROM pg_attribute \
                 WHERE attrelid = 'cvc'::regclass AND attnum > 0"
            ),
            "0"
        );
    });
    let mut s = crate::e2e_drop_column_920::reconnect(&dir);
    ok(&mut s, "ALTER TABLE cv ALTER a SET STATISTICS -1");
    assert_eq!(one(&mut s, TARGETS), "a:- b:500 c:-");
    let _ = child.kill();
}

#[test]
fn adding_a_label_the_type_has_is_skipped_with_a_notice() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    ok(&mut s, "CREATE TYPE cve AS ENUM ('a')");
    assert_eq!(
        notices(&mut s, "ALTER TYPE cve ADD VALUE IF NOT EXISTS 'a'"),
        [(
            "42710".into(),
            "enum label \"a\" already exists, skipping".into()
        )]
    );
    assert_eq!(
        notices(&mut s, "ALTER TYPE cve ADD VALUE IF NOT EXISTS 'b'"),
        []
    );
    assert_eq!(one(&mut s, "SELECT enum_range(NULL::cve)::text"), "{a,b}");
    let _ = child.kill();
}

#[test]
fn changing_fillfactor_keeps_concurrent_writes() {
    let dir = unique_dir();
    let (child, addr) = spawn(&dir);
    let _guard = super::common::ChildGuard(child);
    let mut a = connect(&addr);
    let mut b = connect(&addr);
    ok(&mut a, "CREATE TABLE cf (id int PRIMARY KEY, val int)");
    ok(&mut b, "SET statement_timeout = '2s'");
    for action in ["SET (fillfactor = 70)", "RESET (fillfactor)"] {
        ok(&mut a, "TRUNCATE cf");
        ok(&mut a, "INSERT INTO cf VALUES (1, 10)");
        ok(&mut a, "BEGIN");
        ok(&mut a, &format!("ALTER TABLE cf {action}"));
        assert_eq!(
            one(
                &mut a,
                "SELECT mode FROM pg_locks WHERE relation = 'cf'::regclass \
                 AND pid = pg_backend_pid() AND granted",
            ),
            "ShareUpdateExclusiveLock",
            "{action}"
        );
        ok(&mut a, "INSERT INTO cf VALUES (2, 20)");
        assert_eq!(one(&mut b, "SELECT val FROM cf"), "10");
        ok(&mut b, "INSERT INTO cf VALUES (3, 30)");
        ok(&mut a, "COMMIT");
        assert_eq!(
            ok(&mut b, "SELECT val FROM cf ORDER BY id"),
            ["10", "20", "30"]
        );
    }
    ok(&mut a, "BEGIN");
    ok(
        &mut a,
        "ALTER TABLE cf SET (fillfactor = 70), SET TABLESPACE pg_default",
    );
    assert_eq!(
        one(
            &mut a,
            "SELECT mode FROM pg_locks WHERE relation = 'cf'::regclass \
             AND pid = pg_backend_pid() AND granted",
        ),
        "AccessExclusiveLock"
    );
    ok(&mut a, "ROLLBACK");
}

const ROWS: &str = "SELECT string_agg(val::text, ',' ORDER BY id) FROM cv";
const SET_TARGET: &str = "ALTER TABLE cv ALTER COLUMN val SET STATISTICS 50";

#[test]
fn changing_statistics_targets_keeps_concurrent_changes_and_recovers() {
    let dir = unique_dir();
    let (child, mut a) = start(&dir);
    let mut b = crate::e2e_drop_column_920::reconnect(&dir);
    ok(&mut a, "CREATE TABLE cv (id int PRIMARY KEY, val int)");
    ok(&mut b, "SET statement_timeout = '2s'");
    for isolation in ["READ COMMITTED", "REPEATABLE READ"] {
        ok(&mut a, "TRUNCATE cv");
        ok(&mut a, "INSERT INTO cv VALUES (1, 10), (2, 20)");
        ok(&mut a, &format!("BEGIN ISOLATION LEVEL {isolation}"));
        ok(&mut a, "INSERT INTO cv VALUES (3, 30)");
        ok(&mut a, SET_TARGET);
        assert_eq!(
            one(
                &mut a,
                "SELECT count(*) FROM pg_locks WHERE relation = 'cv'::regclass                  AND pid = pg_backend_pid() AND mode = 'ShareUpdateExclusiveLock' AND granted",
            ),
            "1",
            "{isolation}"
        );
        assert_eq!(one(&mut b, ROWS), "10,20");
        ok(&mut b, "BEGIN");
        ok(&mut b, "UPDATE cv SET val = 11 WHERE id = 1");
        ok(&mut b, "DELETE FROM cv WHERE id = 2");
        ok(&mut b, "INSERT INTO cv VALUES (4, 40)");
        ok(&mut b, "COMMIT");
        assert_eq!(
            one(&mut a, ROWS),
            if isolation == "READ COMMITTED" {
                "11,30,40"
            } else {
                "10,20,30"
            },
            "{isolation}"
        );
        ok(&mut a, "INSERT INTO cv VALUES (5, 50)");
        ok(&mut a, "SAVEPOINT prior_target");
        ok(&mut a, "ALTER TABLE cv ALTER COLUMN val SET STATISTICS 77");
        ok(&mut b, "UPDATE cv SET val = 41 WHERE id = 4");
        ok(&mut a, "ROLLBACK TO prior_target");
        assert_eq!(one(&mut a, TARGETS), "id:- val:50");
        ok(&mut a, "COMMIT");
        assert_eq!(one(&mut b, ROWS), "11,30,41,50", "{isolation}");
        assert_eq!(one(&mut b, TARGETS), "id:- val:50");
    }
    let _guard = super::common::ChildGuard(across_restarts(&dir, child, |s| {
        assert_eq!(one(s, TARGETS), "id:- val:50");
        assert_eq!(one(s, ROWS), "11,30,41,50");
    }));
}

#[test]
fn committing_statistics_targets_keeps_rows_another_transaction_still_owns() {
    let dir = unique_dir();
    let (child, addr) = spawn(&dir);
    let _guard = super::common::ChildGuard(child);
    let mut a = connect(&addr);
    let mut b = connect(&addr);
    ok(&mut a, "CREATE TABLE cv (id int PRIMARY KEY, val int)");
    ok(&mut b, "SET statement_timeout = '2s'");
    for isolation in ["READ COMMITTED", "REPEATABLE READ"] {
        ok(&mut a, "TRUNCATE cv");
        ok(&mut a, "INSERT INTO cv VALUES (1, 10), (2, 20)");
        ok(&mut a, &format!("BEGIN ISOLATION LEVEL {isolation}"));
        ok(&mut a, SET_TARGET);
        ok(&mut b, "BEGIN");
        ok(&mut b, "UPDATE cv SET val = 11 WHERE id = 1");
        ok(&mut b, "DELETE FROM cv WHERE id = 2");
        ok(&mut b, "INSERT INTO cv VALUES (3, 30)");
        ok(&mut a, "COMMIT");
        ok(&mut b, "COMMIT");
        assert_eq!(one(&mut a, ROWS), "11,30", "{isolation}");
        assert_eq!(one(&mut a, TARGETS), "id:- val:50");
    }
}

#[test]
fn changing_statistics_targets_alongside_stronger_ddl_keeps_its_lock() {
    let dir = unique_dir();
    let (child, addr) = spawn(&dir);
    let _guard = super::common::ChildGuard(child);
    let mut a = connect(&addr);
    ok(&mut a, "CREATE TABLE cv (id int PRIMARY KEY, val int)");
    ok(&mut a, "BEGIN");
    ok(
        &mut a,
        "ALTER TABLE cv ALTER COLUMN val SET STATISTICS 50, ADD COLUMN extra int",
    );
    assert_eq!(
        one(
            &mut a,
            "SELECT mode FROM pg_locks WHERE relation = 'cv'::regclass              AND pid = pg_backend_pid() AND granted",
        ),
        "AccessExclusiveLock"
    );
    ok(&mut a, "COMMIT");
    assert_eq!(one(&mut a, TARGETS), "id:- val:50 extra:-");
}

#[test]
fn rolling_back_stronger_ddl_keeps_an_earlier_statistics_edit_and_concurrent_rows() {
    let dir = unique_dir();
    let (child, addr) = spawn(&dir);
    let _guard = super::common::ChildGuard(child);
    let mut a = connect(&addr);
    let mut b = connect(&addr);
    ok(&mut a, "CREATE TABLE cv (id int PRIMARY KEY, val int)");
    ok(&mut b, "SET statement_timeout = '2s'");
    ok(&mut a, "BEGIN ISOLATION LEVEL REPEATABLE READ");
    ok(&mut a, SET_TARGET);
    ok(&mut a, "SAVEPOINT before_shape_change");
    ok(&mut b, "INSERT INTO cv VALUES (1, 10)");
    ok(&mut a, "ALTER TABLE cv ADD COLUMN extra int");
    ok(&mut a, "ROLLBACK TO before_shape_change");
    ok(&mut a, "COMMIT");
    assert_eq!(one(&mut b, TARGETS), "id:- val:50");
    assert_eq!(one(&mut b, ROWS), "10");
}

#[test]
fn rolling_back_to_an_in_place_savepoint_discards_statistics_edits() {
    let dir = unique_dir();
    let (child, addr) = spawn(&dir);
    let _guard = super::common::ChildGuard(child);
    let mut a = connect(&addr);
    let mut b = connect(&addr);
    ok(&mut a, "CREATE TABLE cv (id int PRIMARY KEY, val int)");
    ok(&mut a, "BEGIN");
    ok(&mut a, "INSERT INTO cv VALUES (1, 10)");
    ok(&mut a, "SAVEPOINT before_target");
    ok(&mut a, SET_TARGET);
    ok(&mut a, "INSERT INTO cv VALUES (2, 20)");
    ok(&mut b, "SET statement_timeout = '2s'");
    ok(&mut b, "INSERT INTO cv VALUES (3, 30)");
    ok(&mut a, "ROLLBACK TO before_target");
    ok(&mut a, "COMMIT");
    assert_eq!(one(&mut b, TARGETS), "id:- val:-");
    assert_eq!(one(&mut b, ROWS), "10,30");
}

#[test]
fn statistics_edits_keep_concurrent_rows_when_a_later_command_installs_the_table() {
    let dir = unique_dir();
    let (child, addr) = spawn(&dir);
    let _guard = super::common::ChildGuard(child);
    let mut a = connect(&addr);
    let mut b = connect(&addr);
    ok(&mut a, "CREATE TABLE cv (id int PRIMARY KEY, val int)");
    ok(
        &mut a,
        "ALTER TABLE cv ADD CONSTRAINT valid_val CHECK (val >= 0) NOT VALID",
    );
    ok(&mut a, "BEGIN");
    ok(&mut a, SET_TARGET);
    ok(&mut b, "INSERT INTO cv VALUES (1, 10)");
    ok(&mut a, "ALTER TABLE cv VALIDATE CONSTRAINT valid_val");
    assert_eq!(
        one(
            &mut a,
            "SELECT count(*) FROM pg_locks WHERE relation = 'cv'::regclass              AND pid = pg_backend_pid() AND granted AND mode = 'ShareRowExclusiveLock'",
        ),
        "1"
    );
    assert_eq!(one(&mut b, ROWS), "10");
    ok(&mut a, "COMMIT");
    ok(&mut b, "INSERT INTO cv VALUES (2, 20)");
    assert_eq!(one(&mut b, TARGETS), "id:- val:50");
    assert_eq!(one(&mut b, ROWS), "10,20");
    assert_eq!(
        one(
            &mut b,
            "SELECT convalidated FROM pg_constraint WHERE conname = 'valid_val'"
        ),
        "t"
    );
}

#[test]
fn changing_inherited_statistics_targets_keeps_concurrent_child_rows() {
    let dir = unique_dir();
    let (raw, addr) = spawn(&dir);
    let _guard = super::common::ChildGuard(raw);
    let mut a = connect(&addr);
    let mut b = connect(&addr);
    ok(&mut a, "CREATE TABLE cv (id int, val int)");
    ok(&mut a, "CREATE TABLE child () INHERITS (cv)");
    ok(&mut a, "BEGIN");
    ok(&mut a, SET_TARGET);
    assert_eq!(
        one(
            &mut a,
            "SELECT count(*) FROM pg_locks WHERE relation IN ('cv'::regclass, 'child'::regclass)              AND pid = pg_backend_pid() AND granted AND mode = 'ShareUpdateExclusiveLock'",
        ),
        "2"
    );
    ok(&mut b, "SET statement_timeout = '2s'");
    ok(&mut b, "INSERT INTO child VALUES (3, 30)");
    ok(&mut a, "COMMIT");
    assert_eq!(one(&mut b, ROWS), "30");
    let child_target = "SELECT attstattarget FROM pg_attribute                         WHERE attrelid = 'child'::regclass AND attname = 'val'";
    assert_eq!(one(&mut b, child_target), "50");
    ok(&mut a, "ALTER TABLE ONLY cv ALTER val SET STATISTICS 25");
    assert_eq!(one(&mut b, child_target), "50");
    assert_eq!(one(&mut b, TARGETS), "id:- val:25");
}
