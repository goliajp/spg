//! 9.2.0 — the function behind a built-in binary operator is callable, and
//! an aggregate may fold with a built-in function.
//!
//! PostgreSQL lets any operator's function be called by name: `int4pl(1, 2)`
//! is `1 + 2`. SPG listed the names in `pg_operator.oprcode` and answered
//! `function int4pl(integer, integer) does not exist`, so `CREATE AGGREGATE
//! … (SFUNC = int4pl, …)` failed too. Expected values are PostgreSQL 18.6's
//! for the same statements.

use crate::e2e_drop_column_920::{across_restarts, err, one, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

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
        // a prefix operator's function takes the operand
        ("SELECT int4um(5), int4abs(-5)", "-5|5"),
        (
            "SELECT int4not(5) = ~ 5, numeric_uminus(1.5) = - 1.5, float8abs(-2.5) = @ -2.5, \
             int4um(NULL) IS NULL",
            "t|t|t|t",
        ),
        // a geometric type is named by its oid too
        (
            "SELECT pg_typeof('((0,0),(1,1))'::box)::oid, pg_typeof('(1,2)'::point)::oid, \
             pg_typeof('<(0,0),1>'::circle)::oid, 'box'::regtype::oid, \
             pg_typeof(pg_typeof('((0,0),(1,1))'::box))",
            "603|600|718|603|regtype",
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
        (
            "SELECT int4um(5::bigint)",
            "42883 function int4um(bigint) does not exist",
        ),
        // a prefix operator's function takes one argument
        (
            "SELECT int4um(NULL, 5)",
            "42883 function int4um(unknown, integer) does not exist",
        ),
        // an alias is not a type name
        (
            "SELECT 'serial'::regtype",
            "42704 type \"serial\" does not exist",
        ),
        ("SELECT int4pl(2147483647, 1)", "22003 integer out of range"),
        ("SELECT int4div(1, 0)", "22012 division by zero"),
    ] {
        assert_eq!(err(&mut s, sql), want, "{sql}");
    }
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn an_aggregate_folds_with_a_built_in_function() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    for sql in [
        "CREATE AGGREGATE a1(int) (SFUNC = int4pl, STYPE = int)",
        "CREATE AGGREGATE a2(int) (SFUNC = int4pl, STYPE = int, INITCOND = '0')",
        "CREATE AGGREGATE a3(bigint) (SFUNC = int8pl, STYPE = bigint)",
        "CREATE AGGREGATE a5(text) (SFUNC = textcat, STYPE = text)",
        "CREATE AGGREGATE a6(int) (SFUNC = array_append, STYPE = int[], INITCOND = '{}')",
        "CREATE AGGREGATE a8(float8) (SFUNC = float8pl, STYPE = float8, FINALFUNC = sqrt)",
        "CREATE TABLE ag (i int, b bigint, t text, f float8)",
        "INSERT INTO ag VALUES (1, 10, 'x', 4), (NULL, NULL, NULL, NULL), (2, 20, 'y', 5)",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(
        err(
            &mut s,
            "CREATE AGGREGATE a7(int) (SFUNC = int4pl, STYPE = bigint)"
        ),
        "42883 function int4pl(bigint, integer) does not exist"
    );
    // a built-in function is in `pg_catalog`, nowhere else
    assert_eq!(
        err(
            &mut s,
            "CREATE AGGREGATE a9(int) (SFUNC = public.int4pl, STYPE = int)"
        ),
        "42883 function public.int4pl(integer, integer) does not exist"
    );
    ok(
        &mut s,
        "CREATE AGGREGATE a9(int) (SFUNC = pg_catalog.int4pl, STYPE = int)",
    );
    ok(&mut s, "DROP AGGREGATE a9(int)");
    let mut child = across_restarts(&dir, child, |s| {
        for (sql, want) in [
            // a strict function skips a NULL input; `array_append` is not strict
            (
                "SELECT a1(i), a2(i), a3(b), a5(t), a6(i), a8(f) FROM ag",
                "3|3|30|xy|{1,NULL,2}|3",
            ),
            ("SELECT a1(i) IS NULL, a2(i) FROM ag WHERE false", "t|0"),
            (
                "SELECT string_agg(aggfnoid::regprocedure || ':' || aggtransfn || ':' || \
                 aggfinalfn || ':' || aggtranstype::regtype || ':' || coalesce(agginitval, '-'), \
                 ' ' ORDER BY aggfnoid::regprocedure::text) FROM pg_aggregate \
                 WHERE aggfnoid::text LIKE 'a_'",
                "a1(integer):int4pl:-:integer:- a2(integer):int4pl:-:integer:0 \
                 a3(bigint):int8pl:-:bigint:- a5(text):textcat:-:text:- \
                 a6(integer):array_append:-:integer[]:{} \
                 a8(double precision):float8pl:pg_catalog.sqrt:double precision:-",
            ),
        ] {
            assert_eq!(one(s, sql), want, "{sql}");
        }
    });
    child.kill().unwrap();
    child.wait().unwrap();
}
