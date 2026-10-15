//! 9.2.0 — `ALTER TYPE … ADD | DROP | ALTER | RENAME ATTRIBUTE` changes a
//! composite type, and the values already stored as the type follow it.
//! SPG answered ALTER TYPE and changed nothing (RENAME ATTRIBUTE was a
//! syntax error). Expected values are PostgreSQL 18.6's.

use crate::e2e_drop_column_920::{across_restarts, one, start};
use crate::e2e_error_position_900::refused;
use crate::e2e_table_locks_920::{err_detail, ok, unique_dir};

#[test]
fn alter_type_changes_a_composite_and_its_stored_values() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    for sql in [
        "CREATE TYPE ty AS (a int, b text)",
        "CREATE TYPE mood AS ENUM ('x')",
        "CREATE TABLE v (c ty, d ty[])",
        "INSERT INTO v VALUES (ROW(1, 'x'), '{\"(2,y)\"}')",
        "ALTER TYPE ty ADD ATTRIBUTE e numeric(5,2)",
        "ALTER TYPE ty DROP ATTRIBUTE IF EXISTS z",
        "ALTER TYPE ty RENAME ATTRIBUTE b TO bb",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(
        one(&mut s, "SELECT (c).bb, c, d FROM v"),
        "x|(1,x,)|{\"(2,y,)\"}"
    );
    for (sql, code, message) in [
        (
            "ALTER TYPE ty ADD ATTRIBUTE a int",
            "42701",
            "column \"a\" of relation \"ty\" already exists",
        ),
        (
            "ALTER TYPE ty DROP ATTRIBUTE z",
            "42703",
            "column \"z\" of relation \"ty\" does not exist",
        ),
        (
            "ALTER TYPE ty ALTER ATTRIBUTE e TYPE int",
            "0A000",
            "cannot alter type \"ty\" because column \"v.d\" uses it",
        ),
        (
            "ALTER TYPE ty RENAME ATTRIBUTE z TO zz",
            "42703",
            "column \"z\" does not exist",
        ),
        (
            "ALTER TYPE ty RENAME ATTRIBUTE a TO bb",
            "42701",
            "column \"bb\" of relation \"ty\" already exists",
        ),
        (
            "ALTER TYPE mood ADD ATTRIBUTE q int",
            "42P01",
            "relation \"mood\" does not exist",
        ),
        // the second action fails, and the first is undone with it
        (
            "ALTER TYPE ty DROP ATTRIBUTE bb, ADD ATTRIBUTE a int",
            "42701",
            "column \"a\" of relation \"ty\" already exists",
        ),
    ] {
        let (got_code, got, _) = refused(&mut s, sql);
        assert_eq!((got_code.as_str(), got.as_str()), (code, message), "{sql}");
    }
    ok(
        &mut s,
        "ALTER TYPE ty DROP ATTRIBUTE bb, ADD ATTRIBUTE bb text",
    );
    for sql in [
        "CREATE TYPE t2 AS (x int)",
        "ALTER TYPE t2 ALTER ATTRIBUTE x SET DATA TYPE bigint",
        "ALTER TYPE t2 ADD ATTRIBUTE y ty CASCADE",
    ] {
        ok(&mut s, sql);
    }
    let mut child = across_restarts(&dir, child, |s| {
        assert_eq!(
            one(s, "SELECT c, (c).bb, d FROM v"),
            "(1,,)|NULL|{\"(2,,)\"}"
        );
        assert_eq!(
            one(
                s,
                "SELECT format_type(atttypid, atttypmod), attname FROM pg_attribute \
                 WHERE attrelid = 't2'::regclass AND attnum > 0 ORDER BY attnum"
            ),
            "bigint|x,ty|y"
        );
    });
    let mut s = crate::e2e_drop_column_920::reconnect(&dir);
    ok(&mut s, "DROP TYPE t2");
    assert_eq!(
        err_detail(&mut s, "DROP TYPE ty"),
        (
            String::from("2BP01 cannot drop type ty because other objects depend on it"),
            String::from(
                "column d of table v depends on type ty[]\ncolumn c of table v depends on type ty"
            )
        )
    );
    child.kill().unwrap();
    child.wait().unwrap();
}
