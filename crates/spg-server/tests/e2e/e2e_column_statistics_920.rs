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
