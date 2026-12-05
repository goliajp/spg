//! 9.2.0 — a COLLATE clause does not type an untyped literal: on
//! PostgreSQL 18.6 `pg_typeof('ab ' collate "C")` is still `unknown`,
//! where SPG answered `text`. A cast or an operator still types it, and
//! an unknown collation is still refused. Expected values are
//! PostgreSQL 18.6's.

use crate::e2e_drop_column_920::{err, one, start};
use crate::e2e_table_locks_920::unique_dir;

#[test]
fn a_collated_literal_stays_unknown() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for (sql, want) in [
        ("SELECT pg_typeof('ab ' COLLATE \"C\")", "unknown"),
        ("SELECT pg_typeof(('ab' COLLATE \"C\"))", "unknown"),
        (
            "SELECT pg_typeof('ab ' COLLATE \"C\" COLLATE \"POSIX\")",
            "unknown",
        ),
        ("SELECT pg_typeof(NULL COLLATE \"C\")", "unknown"),
        ("SELECT pg_typeof('ab' COLLATE \"C\")::oid::text", "705"),
        ("SELECT pg_typeof(('ab ' COLLATE \"C\")::text)", "text"),
        ("SELECT pg_typeof(('ab' COLLATE \"C\") || 'x')", "text"),
        ("SELECT ('ab ' COLLATE \"C\" = 'ab')::text", "false"),
    ] {
        assert_eq!(one(&mut s, sql), want, "{sql}");
    }
    assert!(
        err(&mut s, "SELECT pg_typeof('ab' COLLATE \"nope\")").starts_with("42704"),
        "unknown collation"
    );
    let _ = child.kill();
    let _ = child.wait();
}
