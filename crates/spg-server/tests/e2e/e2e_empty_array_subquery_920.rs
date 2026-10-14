//! 9.2.0 — `ARRAY(subquery)` over no rows is an empty array of the
//! subquery's type, as on PostgreSQL 18.6: `{}`, not NULL, so `IS NULL`
//! is false, `|| 7` appends, `cardinality` is 0 and `pg_typeof` names the
//! array type, whether the subquery reads the outer row or not. SPG
//! answered NULL: the `array_agg` it is made of has no rows to aggregate.
//! An array of arrays is typed by the arrays it stacks (`integer[]` for
//! `ARRAY(SELECT ARRAY[1] …)`), which SPG's stacked type does not name.

use crate::e2e_drop_column_920::{one, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn an_array_of_no_rows_is_empty() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    ok(&mut s, "CREATE TABLE tz (a int[])");
    ok(&mut s, "INSERT INTO tz VALUES (NULL), (ARRAY[1])");
    for (sql, want) in [
        (
            "SELECT array(SELECT 1 WHERE false), array(SELECT 1 WHERE false) IS NULL",
            "{}|f",
        ),
        (
            "SELECT pg_typeof(array(SELECT 1 WHERE false)), \
             pg_typeof(array(SELECT 'a'::text WHERE false)), \
             array(SELECT 1 WHERE false) = '{}'::int[], \
             cardinality(array(SELECT 1 WHERE false))",
            "integer[]|text[]|t|0",
        ),
        (
            "SELECT array(SELECT n FROM generate_series(1,3) n WHERE n > 5) || 7",
            "{7}",
        ),
        (
            "SELECT array(SELECT 'a'::text WHERE false), array(SELECT 1.5 WHERE false), \
             coalesce(array(SELECT 1 WHERE false), '{9}')",
            "{}|{}|{}",
        ),
        ("SELECT array(SELECT 1 FROM tz WHERE false)", "{}"),
        // arrays of arrays: the type of the arrays stacked
        (
            "SELECT array(SELECT ARRAY[1] WHERE false), \
             array(SELECT ARRAY[1] WHERE false) IS NULL, \
             cardinality(array(SELECT ARRAY[1] WHERE false)), \
             array(SELECT ARRAY[1] WHERE false) || ARRAY[7]",
            "{}|f|0|{7}",
        ),
        (
            "SELECT pg_typeof(array(SELECT ARRAY[1] WHERE false)), \
             pg_typeof(array(SELECT ARRAY[true] WHERE false)), \
             pg_typeof(array(SELECT ARRAY[now()::date] WHERE false)), \
             pg_typeof(array(SELECT ARRAY[1.5] WHERE false)), \
             pg_typeof(array(SELECT a FROM tz WHERE false))",
            "integer[]|boolean[]|date[]|numeric[]|integer[]",
        ),
    ] {
        assert_eq!(one(&mut s, sql), want, "{sql}");
    }
    // one that reads the outer row
    assert_eq!(
        ok(
            &mut s,
            "SELECT a, array(SELECT x FROM unnest(a) AS t(x) WHERE x > 5) FROM tz ORDER BY 1"
        ),
        ["{1}|{}", "NULL|{}"]
    );
    // the same one twice: the second is answered from the per-row cache
    ok(&mut s, "CREATE TABLE ev (id int, at timestamptz)");
    ok(&mut s, "INSERT INTO ev VALUES (1, now())");
    assert_eq!(
        ok(
            &mut s,
            "SELECT array(SELECT e.id FROM ev e WHERE e.id = o.id + 10), \
             pg_typeof(array(SELECT e.id FROM ev e WHERE e.id = o.id + 10)), \
             (SELECT e.at FROM ev e WHERE e.id = o.id + 10), \
             pg_typeof((SELECT e.at FROM ev e WHERE e.id = o.id + 10)) FROM ev o"
        ),
        ["{}|integer[]|NULL|timestamp with time zone"]
    );
    child.kill().unwrap();
    child.wait().unwrap();
}
