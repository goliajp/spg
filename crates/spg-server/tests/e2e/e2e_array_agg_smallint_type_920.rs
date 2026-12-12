//! 9.2.0 — `array_agg` over smallint is smallint[] before it has a value
//! too: SPG's planned type was integer[], so `pg_typeof` over no or only
//! NULL rows said integer[] and CREATE TABLE AS refused the smallint[]
//! values it then met. Expected answers are PostgreSQL 18.6's.

use crate::common::ChildGuard;
use crate::e2e_drop_column_920::{one, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn array_agg_over_smallint_is_smallint_array() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _child = ChildGuard(child);
    ok(&mut s, "CREATE TABLE sm (x smallint)");
    ok(&mut s, "INSERT INTO sm VALUES (1), (2)");
    for (sql, want) in [
        (
            "SELECT pg_typeof(array_agg(x)), array_agg(x) FROM sm",
            "smallint[]|{1,2}",
        ),
        (
            "SELECT pg_typeof(array_agg(x)) FROM (VALUES (NULL::smallint)) s(x)",
            "smallint[]",
        ),
        (
            "SELECT pg_typeof(array_agg(x)) FROM sm WHERE false",
            "smallint[]",
        ),
    ] {
        assert_eq!(one(&mut s, sql), want, "{sql}");
    }
    ok(&mut s, "CREATE TABLE sma AS SELECT array_agg(x) a FROM sm");
    assert_eq!(
        one(&mut s, "SELECT pg_typeof(a), a FROM sma"),
        "smallint[]|{1,2}"
    );
}
