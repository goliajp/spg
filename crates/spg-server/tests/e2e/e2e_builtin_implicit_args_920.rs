//! A built-in call reaches its overload through PostgreSQL 18.6's implicit
//! conversions: `round(r)` over a real is `round(double precision)`,
//! `gcd(s, 2)` over a smallint is `gcd(integer, integer)`, `div(s, '2')`
//! reads its string as a numeric, and `round(n)`
//! over an integer answers a double precision. SPG refused the real and the
//! smallint ("function round(real) does not exist") and answered `round(n)`
//! as an integer. The answers are PostgreSQL's but for `cbrt`, where SPG
//! keeps the correctly rounded result.

use crate::e2e_drop_column_920::{one, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

const VALUES: &[(&str, &str)] = &[
    ("round(r)", "2"),
    ("trunc(r)", "2"),
    ("sqrt(r)", "1.5811388300841898"),
    ("ln(r)", "0.9162907318741551"),
    ("exp(r)", "12.182493960703473"),
    ("sign(r)", "1"),
    ("ceil(r)", "3"),
    ("floor(r)", "2"),
    ("abs(r)", "2.5"),
    ("round(s, 1)", "3.0"),
    ("mod(s, 2::bigint)", "1"),
    ("gcd(s, 2)", "1"),
    ("btrim(c)", "ab"),
    ("repeat(c, 2)", "abab"),
    ("round(1.5::real)", "2"),
    ("sqrt(2::real)", "1.4142135623730951"),
    ("round(2::smallint, 1)", "2.0"),
    ("degrees(r)", "143.2394487827058"),
    ("trunc(s, 1)", "3.0"),
    ("log(r)", "0.3979400086720376"),
    ("log10(s)", "0.47712125471966244"),
    ("factorial(s)", "6"),
    ("div(s, 2)", "1"),
    // a polymorphic parameter takes its argument as it is
    ("array_length(arr, (s - 2)::smallint)", "3"),
    ("array_position(arr, 3, (s - 2)::smallint)", "3"),
    // an untyped string takes its parameter's type
    ("div(s, '2')", "1"),
    ("power(s, '2')", "9"),
    ("mod(s, '2')", "1"),
    ("trunc(s, '1')", "3.0"),
    ("atan2(r, '1')", "1.1902899496825317"),
    ("left(v, '1')", "7"),
    ("repeat(c, '2')", "abab"),
];

#[test]
fn a_built_in_takes_its_arguments_by_implicit_conversion() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    ok(
        &mut s,
        "create table t (r real, s smallint, v varchar(3), c char(2), arr int[])",
    );
    // resolved before a row is read
    for (e, _) in VALUES {
        ok(&mut s, &format!("select {e} from t"));
    }
    ok(
        &mut s,
        "insert into t values (2.5, 3, '7', 'ab', '{1,2,3}')",
    );
    for (e, want) in VALUES {
        assert_eq!(one(&mut s, &format!("select {e} from t")), *want, "{e}");
    }
}

#[test]
fn a_converted_argument_gives_the_overloads_result_type() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    ok(
        &mut s,
        "create table t (n int, s smallint, r real, b bigint, v varchar(3), d date)",
    );
    ok(
        &mut s,
        "insert into t values (7, 3, 2.5, 9, 'ab', '2020-01-02')",
    );
    ok(&mut s, "set timezone = 'UTC'");
    assert_eq!(
        one(
            &mut s,
            "select pg_typeof(round(n)), round(n), pg_typeof(sqrt(n)), sqrt(n), pg_typeof(abs(s)), pg_typeof(exp(b)), exp(b), pg_typeof(ln(n)), pg_typeof(power(n, 2)), power(n, 2), pg_typeof(trunc(n)), pg_typeof(floor(n)), floor(n), pg_typeof(date_trunc('day', d)), date_trunc('day', d), pg_typeof(upper(v)), pg_typeof(mod(s, n)), pg_typeof(degrees(n)), pg_typeof(to_char(d, 'YYYY')), to_char(d, 'YYYY-MM-DD HH24') from t"
        ),
        "double precision|7|double precision|2.6457513110645907|smallint|double precision|8103.083927575384|double precision|double precision|49|double precision|double precision|7|timestamp with time zone|2020-01-02 00:00:00+00|text|integer|double precision|text|2020-01-02 00"
    );
}

/// A user function of the name takes part in the resolution: its exact
/// match wins over the built-in reached by conversion, and
/// `pg_catalog.sqrt` still reaches the built-in.
#[test]
fn a_user_function_of_the_name_is_resolved_with_the_built_ins() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    for sql in [
        "create table t (r real)",
        "insert into t values (2.5)",
        "create function sqrt(real) returns text language sql as 'select ''mine'''",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(one(&mut s, "select sqrt(r) from t"), "mine");
    assert_eq!(
        one(&mut s, "select pg_catalog.sqrt(r) from t"),
        "1.5811388300841898"
    );
}
