//! 9.2.0 — a cast between arrays of numbers or booleans converts element
//! by element, and an `ARRAY[…]` under the cast has it applied to each
//! element first, as on PostgreSQL. SPG refused every such cast that
//! changed the element type (`ARRAY[1.5, 2.5]::int[]` answered
//! `::INT[] does not accept numeric[]`). Expected values are PostgreSQL
//! 18.6's.

use crate::e2e_drop_column_920::{err, one, start};
use crate::e2e_table_locks_920::unique_dir;

#[test]
fn an_array_cast_converts_each_element() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for (sql, want) in [
        ("SELECT ARRAY[1.5, 2.5]::int[]", "{2,3}"),
        ("SELECT ARRAY[1.5, 2.5]::bigint[]", "{2,3}"),
        ("SELECT ARRAY[1.5, 2.5]::smallint[]", "{2,3}"),
        ("SELECT ARRAY[1.5]::int2[]", "{2}"),
        ("SELECT ARRAY[1, 2]::numeric[]", "{1,2}"),
        ("SELECT ARRAY[1, 2]::float8[]", "{1,2}"),
        ("SELECT ARRAY[1, NULL]::numeric[]", "{1,NULL}"),
        ("SELECT ARRAY[1, 2]::bigint[]::int[]", "{1,2}"),
        ("SELECT '{1.5,2.5}'::numeric[]::int[]", "{2,3}"),
        ("SELECT '{1.5}'::numeric[]::smallint[]", "{2}"),
        (
            "SELECT x::smallint[] FROM (SELECT ARRAY[1.5] AS x) s",
            "{2}",
        ),
        ("SELECT ARRAY[true]::int[]", "{1}"),
        ("SELECT ARRAY[1]::boolean[]", "{t}"),
        ("SELECT '{1}'::int[]::boolean[]", "{t}"),
        ("SELECT ARRAY[1, 2]::text[]::int[]", "{1,2}"),
        (
            "SELECT pg_typeof(ARRAY[1.5]::smallint[])::text",
            "smallint[]",
        ),
        // each element is cast before they meet: the numeric 2.5 rounds up
        ("SELECT ARRAY[1.25::float8, 2.5]::int[]", "{1,3}"),
        ("SELECT ARRAY[1.25::float8, 2.5]::numeric[]", "{1.25,2.5}"),
    ] {
        assert_eq!(one(&mut s, sql), want, "{sql}");
    }
    assert_eq!(
        err(&mut s, "SELECT ARRAY[3000000000]::int[]"),
        "22003 integer out of range"
    );
    let _ = child.kill();
}
