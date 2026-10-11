//! 9.2.0 — `INSERT … ON CONFLICT` refuses a DEFERRABLE arbiter (55000)
//! once there is a row to check, as PostgreSQL 18.6 does; a statement
//! with no row, and a target that infers only an immediate constraint,
//! run. SPG ran them all.

use crate::e2e_drop_column_920::{one, start};
use crate::e2e_error_position_900::{field, query};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn a_deferrable_arbiter_is_refused() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE TABLE k (id int, CONSTRAINT uk UNIQUE (id) DEFERRABLE INITIALLY DEFERRED)",
        "INSERT INTO k VALUES (1)",
        "CREATE TABLE k2 (id int PRIMARY KEY DEFERRABLE, v int UNIQUE)",
    ] {
        ok(&mut s, sql);
    }
    for sql in [
        "INSERT INTO k VALUES (5) ON CONFLICT DO NOTHING",
        "INSERT INTO k VALUES (1) ON CONFLICT (id) DO NOTHING",
        "INSERT INTO k VALUES (1) ON CONFLICT ON CONSTRAINT uk DO NOTHING",
        "INSERT INTO k2 VALUES (1, 2) ON CONFLICT (id) DO UPDATE SET v = 3",
    ] {
        let msgs = query(&mut s, sql);
        let e = msgs.iter().find(|m| m.ty == b'E').expect(sql);
        assert_eq!(field(&e.body, b'C').as_deref(), Some("55000"), "{sql}");
        assert_eq!(
            field(&e.body, b'M').as_deref(),
            Some(
                "ON CONFLICT does not support deferrable unique constraints/exclusion \
                 constraints as arbiters"
            ),
            "{sql}"
        );
    }
    ok(
        &mut s,
        "INSERT INTO k SELECT 6 WHERE false ON CONFLICT DO NOTHING",
    );
    ok(
        &mut s,
        "INSERT INTO k2 VALUES (1, 1) ON CONFLICT (v) DO NOTHING",
    );
    ok(
        &mut s,
        "INSERT INTO k2 VALUES (9, 1) ON CONFLICT (v) DO UPDATE SET v = 10",
    );
    assert_eq!(one(&mut s, "SELECT * FROM k2 ORDER BY 1"), "1|10");
    assert_eq!(one(&mut s, "SELECT count(*) FROM k"), "1");
    child.kill().unwrap();
    child.wait().unwrap();
}
