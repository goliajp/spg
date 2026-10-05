//! 9.2.0 — `::regtype` inside an aggregate's argument names a user type,
//! as it does everywhere else. The compiled argument path cast without
//! the catalog, so `max(oid::regtype::text)` over a user type answered
//! its oid. Expected values are PostgreSQL 18.6's.

use crate::e2e_drop_column_920::{one, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn regtype_names_a_user_type_inside_an_aggregate() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE TYPE rte AS ENUM ('a')",
        "CREATE TABLE rz (o oid, g int)",
        "INSERT INTO rz VALUES ('rte'::regtype::oid, 1), ('int4'::regtype::oid, 1)",
    ] {
        ok(&mut s, sql);
    }
    for (sql, want) in [
        (
            "SELECT max(oid::regtype::text) FROM pg_type WHERE typname = 'rte'",
            "rte",
        ),
        (
            "SELECT array_agg(oid::regtype) FROM pg_type WHERE typname = 'rte'",
            "{rte}",
        ),
        (
            "SELECT string_agg(o::regtype::text, ',' ORDER BY o) FROM rz",
            "integer,rte",
        ),
        (
            "SELECT count(*), max(o::regtype::text) FROM rz GROUP BY g",
            "2|rte",
        ),
        ("SELECT max('x' || o::regtype) FROM rz", "xrte"),
        (
            "SELECT 'x' || (SELECT oid FROM pg_type WHERE typname = 'rte')::regtype",
            "xrte",
        ),
    ] {
        assert_eq!(one(&mut s, sql), want, "{sql}");
    }
    let _ = child.kill();
}
