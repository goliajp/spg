//! 9.2.0 — the columns of a LATERAL subquery that reads the outer row have
//! the types of what they compute, as on PostgreSQL 18.6. SPG could not run
//! such a subquery to learn its columns and typed every one as text, so a
//! timestamptz came back without its offset and a jsonb as json.

use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn a_lateral_item_keeps_its_type() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    ok(&mut s, "SET TimeZone = 'UTC'");
    ok(&mut s, "CREATE TABLE lt (id int, j jsonb, at timestamptz)");
    ok(
        &mut s,
        "INSERT INTO lt VALUES (2, '{\"k\": [1, 2]}', '2026-01-01 00:00+00')",
    );
    for (sql, want) in [
        (
            "SELECT s.v FROM lt l, LATERAL (SELECT l.at AS v) s",
            "2026-01-01 00:00:00+00",
        ),
        (
            "SELECT s.v, pg_typeof(s.v) FROM lt l, LATERAL (SELECT l.j AS v) s",
            "{\"k\": [1, 2]}|jsonb",
        ),
        (
            "SELECT s.v, s.w FROM lt l, \
             LATERAL (SELECT l.at + interval '1 day' AS v, l.id + 1 AS w) s",
            "2026-01-02 00:00:00+00|3",
        ),
    ] {
        assert_eq!(ok(&mut s, sql), [want], "{sql}");
    }
    child.kill().unwrap();
    child.wait().unwrap();
}
