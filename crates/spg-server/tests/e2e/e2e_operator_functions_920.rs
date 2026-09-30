//! 9.2.0 — the function behind a built-in binary operator is callable.
//!
//! PostgreSQL lets any operator's function be called by name: `int4pl(1, 2)`
//! is `1 + 2`. SPG listed the names in `pg_operator.oprcode` and answered
//! `function int4pl(integer, integer) does not exist`. Expected values are
//! PostgreSQL 18.6's for the same statements.

use crate::e2e_drop_column_920::{err, one, start};
use crate::e2e_table_locks_920::unique_dir;

#[test]
fn an_operators_function_is_called_by_name() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for (sql, want) in [
        (
            "SELECT int4pl(1,2), int8pl(1,2), float8pl(1.5,2), int4mi(5,3), int4mul(6,7), \
             int4div(7,2)",
            "3|3|3.5|2|42|3",
        ),
        (
            "SELECT pg_typeof(int4pl(1,2)), pg_typeof(int8pl(1,2)), pg_typeof(float8pl(1.5,2))",
            "integer|bigint|double precision",
        ),
        ("SELECT int4pl(1, NULL) IS NULL", "t"),
        (
            "SELECT int4lt(1,2), texteq('a','a'), int4eq(3,3), textcat('a','b')",
            "t|t|t|ab",
        ),
        // a number widens and a string literal is read as the argument's type
        ("SELECT int4pl(1::smallint, 2), int4pl('1', '2')", "3|3"),
        (
            "SELECT numeric_add(1.5, 2.25), date_pli('2026-01-01', 3), \
             interval_pl('1 day', '2 hours')",
            "3.75|2026-01-04|1 day 02:00:00",
        ),
        (
            "SELECT int48pl(1, 2::bigint), pg_typeof(int48pl(1, 2::bigint))",
            "3|bigint",
        ),
        // one function behind two operators (`&&` and `?#`)
        (
            "SELECT box_overlap('((0,0),(1,1))'::box, '((0,0),(2,2))'::box), \
             box_overlap('((0,0),(1,1))'::box, '((5,5),(6,6))'::box)",
            "t|f",
        ),
    ] {
        assert_eq!(one(&mut s, sql), want, "{sql}");
    }
    for (sql, want) in [
        (
            "SELECT int4pl(1::bigint, 2)",
            "42883 function int4pl(bigint, integer) does not exist",
        ),
        (
            "SELECT int4pl(1.5, 2)",
            "42883 function int4pl(numeric, integer) does not exist",
        ),
        (
            "SELECT int4pl(1, 2, 3)",
            "42883 function int4pl(integer, integer, integer) does not exist",
        ),
        // a prefix operator's function takes one argument
        (
            "SELECT int4um(NULL, 5)",
            "42883 function int4um(unknown, integer) does not exist",
        ),
        ("SELECT int4pl(2147483647, 1)", "22003 integer out of range"),
        ("SELECT int4div(1, 0)", "22012 division by zero"),
    ] {
        assert_eq!(err(&mut s, sql), want, "{sql}");
    }
    child.kill().unwrap();
    child.wait().unwrap();
}
