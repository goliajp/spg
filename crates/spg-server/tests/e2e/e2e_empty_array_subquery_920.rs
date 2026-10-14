//! 9.2.0 — `ARRAY(subquery)` over no rows is an empty array of the
//! subquery's type, as on PostgreSQL 18.6: `{}`, not NULL, so `IS NULL`
//! is false, `|| 7` appends, `cardinality` is 0 and `pg_typeof` names the
//! array type, whether the subquery reads the outer row or not. SPG
//! answered NULL: the `array_agg` it is made of has no rows to aggregate.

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
    child.kill().unwrap();
    child.wait().unwrap();
}
