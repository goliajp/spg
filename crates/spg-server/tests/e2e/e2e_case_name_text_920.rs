//! `name` and `text` are one string category, as on PostgreSQL 18.6: a
//! CASE or COALESCE mixing them resolves (it was refused as "CASE types
//! USER-DEFINED and text cannot be matched"), and `name` is called `name`
//! where a type is named, never USER-DEFINED. Expected values are
//! PostgreSQL 18.6's.

use crate::e2e_drop_column_920::{one, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn name_and_text_resolve_together() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    for (sql, want) in [
        (
            "select case when true then 'a'::text else 'b'::name end",
            "a",
        ),
        (
            "select case when false then 'a'::name else 'b'::text end",
            "b",
        ),
        ("select coalesce(null::name, 'c'::text)", "c"),
        (
            "select data_type from information_schema.columns \
             where table_name = 'pg_class' and column_name = 'relname'",
            "name",
        ),
    ] {
        assert_eq!(one(&mut s, sql), want, "{sql}");
    }
    ok(&mut s, "create table tn (n name)");
    let q = "select data_type || '/' || udt_name from information_schema.columns where table_name = 'tn'";
    assert_eq!(one(&mut s, q), "name/name");
}
