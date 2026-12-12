//! 9.2.0 — there is no cast between regclass and regtype: PostgreSQL
//! refuses `'pg_class'::regclass::regtype` with 42846 at the cast; SPG
//! answered 42883 `::regtype / ::regclass accepts TEXT (name) or integer
//! (oid), got regclass`. Expected answers are PostgreSQL 18.6's.

use crate::common::ChildGuard;
use crate::e2e_error_position_900::{at, open, refused};
use crate::e2e_table_locks_920::{spawn, unique_dir};

#[test]
fn regclass_does_not_cast_to_regtype() {
    let dir = unique_dir();
    let (child, addr) = spawn(&dir);
    let _child = ChildGuard(child);
    let mut s = open(&addr);
    for (sql, cast, from, to) in [
        (
            "SELECT 'pg_class'::regclass::regtype",
            "::regtype",
            "regclass",
            "regtype",
        ),
        (
            "SELECT 'int4'::regtype::regclass",
            "::regclass",
            "regtype",
            "regclass",
        ),
    ] {
        assert_eq!(
            refused(&mut s, sql),
            (
                String::from("42846"),
                format!("cannot cast type {from} to {to}"),
                Some(at(sql, cast)),
            ),
            "{sql}"
        );
    }
}
