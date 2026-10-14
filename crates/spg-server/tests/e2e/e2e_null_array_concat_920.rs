//! 9.2.0 — `||` with a NULL operand beside an array, as on PostgreSQL
//! 18.6: a NULL array is an empty one (`NULL::int[] || 7` is `{7}`, and
//! so is `array_agg(n) || 7` over no rows), and a NULL element goes into
//! the array (`ARRAY[1] || NULL::int` is `{1,NULL}`). SPG answered NULL
//! for the first and dropped the element from the second, because the
//! values alone cannot tell a NULL array from a NULL element.

use crate::e2e_drop_column_920::{one, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn a_null_beside_an_array_is_read_by_its_type() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    ok(&mut s, "CREATE TABLE e (n int, a int[])");
    ok(&mut s, "INSERT INTO e VALUES (1, NULL)");
    for (sql, want) in [
        (
            "SELECT NULL::int[] || 7, 7 || NULL::int[], NULL::int[] || ARRAY[1,2], \
             ARRAY[1,2] || NULL::int[], NULL::int[] || NULL::int[]",
            "{7}|{7}|{1,2}|{1,2}|NULL",
        ),
        (
            "SELECT NULL::text[] || 'a'::text, 'a'::text || NULL::text[], NULL::text || 'a', \
             NULL::int[] || NULL::int",
            "{a}|{a}|NULL|{NULL}",
        ),
        (
            "SELECT ARRAY[1] || NULL::int, NULL::int || ARRAY[1]",
            "{1,NULL}|{NULL,1}",
        ),
        ("SELECT a || n, n || a, a || a FROM e", "{1}|{1}|NULL"),
        ("SELECT array_agg(n) || 7 FROM e WHERE false", "{7}"),
        ("SELECT count(*) FROM e WHERE a || n = ARRAY[1]", "1"),
        (
            "SELECT pg_typeof(NULL::int[] || NULL::int), NULL::text[] || NULL::text, \
             NULL::int[] || NULL::int[] IS NULL",
            "integer[]|{NULL}|t",
        ),
        // a NULL cast to a type keeps it when the predicate is folded
        (
            "SELECT count(*) FROM e WHERE (ARRAY[2] || NULL::int) = ARRAY[2, NULL]",
            "1",
        ),
        (
            "SELECT array_append(NULL::int[], 3), \
             array_prepend(NULL::int, NULL::int[]) IS NULL, \
             array_append(NULL::text[], NULL::text), array_append(a, n) FROM e",
            "{3}|f|{NULL}|{1}",
        ),
    ] {
        assert_eq!(one(&mut s, sql), want, "{sql}");
    }
    child.kill().unwrap();
    child.wait().unwrap();
}
