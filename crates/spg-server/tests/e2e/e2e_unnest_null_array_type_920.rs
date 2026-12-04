//! 9.2.0 — an array of typed NULLs keeps its element type: `ARRAY[NULL::int]`
//! is `integer[]`, and `unnest` of it gives `integer` rows. SPG built a
//! text array when no element had a value, so the rows read as `text`; an
//! empty array read the same way. Expected values are PostgreSQL 18.6's.

use crate::e2e_drop_column_920::{one, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn an_array_of_typed_nulls_unnests_as_its_element_type() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for (sql, want) in [
        (
            "SELECT pg_typeof(x)::text FROM unnest(array[null::int]) x",
            "integer",
        ),
        (
            "SELECT string_agg(pg_typeof(x)::text, ',') FROM unnest(array[null::bigint, null]) x",
            "bigint,bigint",
        ),
        (
            "SELECT pg_typeof(x)::text FROM unnest(array[null::numeric]) x",
            "numeric",
        ),
        (
            "SELECT pg_typeof(x)::text FROM unnest(array[null::boolean]) x",
            "boolean",
        ),
        (
            "SELECT pg_typeof(x)::text FROM unnest(array[null::date]) x",
            "date",
        ),
        (
            "SELECT pg_typeof(x)::text FROM unnest(array[null::timestamptz]) x",
            "timestamp with time zone",
        ),
        (
            "SELECT pg_typeof(x)::text FROM unnest(array[null::jsonb]) x",
            "jsonb",
        ),
        (
            "SELECT pg_typeof(x)::text FROM unnest(array[null::varchar]) x",
            "character varying",
        ),
        (
            "SELECT pg_typeof(x + 1)::text FROM unnest(array[null::int]) x",
            "integer",
        ),
        (
            "SELECT pg_typeof(w)::text FROM unnest(array[1], array[null::bool]) AS t(u, w)",
            "boolean",
        ),
        (
            "SELECT pg_typeof(x)::text FROM unnest(array[null::int]) WITH ORDINALITY AS t(x, n)",
            "integer",
        ),
        (
            "SELECT pg_typeof(min(x))::text FROM unnest('{}'::date[]) x",
            "date",
        ),
        ("SELECT pg_typeof(array[null::int])::text", "integer[]"),
        ("SELECT (array[null::int] || 5)::text", "{NULL,5}"),
    ] {
        assert_eq!(one(&mut s, sql), want, "{sql}");
    }
    ok(
        &mut s,
        "CREATE TABLE ut AS SELECT x FROM unnest(array[null::int]) x",
    );
    assert_eq!(
        one(
            &mut s,
            "SELECT format_type(atttypid, atttypmod) FROM pg_attribute \
             WHERE attrelid = 'ut'::regclass AND attname = 'x'"
        ),
        "integer"
    );
    let _ = child.kill();
    let _ = child.wait();
}
