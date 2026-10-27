//! 9.2.0 — the array a VARIADIC parameter receives has the type the
//! parameter declares, as in PostgreSQL 18.6. SPG typed it by the values
//! passed: `f(variadic a numeric[])` called as `f(1.5, 2)` saw a `text[]`,
//! as `f(1, 2)` an `integer[]`, and as `f(variadic array[1, 2])` the
//! array unchanged.

use crate::common;
use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::{err_detail, ok, unique_dir};

#[test]
fn a_variadic_parameter_receives_its_declared_array_type() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = common::ChildGuard(child);
    let body = "language sql as $$ select pg_typeof(a)::text || ' ' || a::text $$";
    ok(
        &mut s,
        &format!("create function vf(variadic a numeric[]) returns text {body}"),
    );
    ok(
        &mut s,
        &format!("create function vi(variadic a integer[]) returns text {body}"),
    );
    ok(
        &mut s,
        &format!("create function va(variadic a anyarray) returns text {body}"),
    );
    ok(
        &mut s,
        "create function vp(x int, variadic a bigint[]) returns text language sql \
         as $$ select x || ' ' || pg_typeof(a)::text || ' ' || a::text $$",
    );
    let e39 = format!("1{}", "0".repeat(39));
    for (sql, want) in [
        ("select vf(1.5, 2)", String::from("numeric[] {1.5,2}")),
        ("select vf(1, 2)", String::from("numeric[] {1,2}")),
        ("select vf(1e39, 'NaN')", format!("numeric[] {{{e39},NaN}}")),
        (
            "select vf(variadic array[1, 2])",
            String::from("numeric[] {1,2}"),
        ),
        ("select vi(1, 2)", String::from("integer[] {1,2}")),
        ("select va(1, 2)", String::from("integer[] {1,2}")),
        ("select vp(7, 1, 2)", String::from("7 bigint[] {1,2}")),
    ] {
        assert_eq!(ok(&mut s, sql), [want], "{sql}");
    }
    assert_eq!(
        err_detail(&mut s, "select vf('x')").0,
        "22P02 invalid input syntax for type numeric: \"x\""
    );
}

#[test]
fn a_variadic_call_resolves_as_postgresql_chooses_a_function() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = common::ChildGuard(child);
    let body = "language sql as $$ select pg_typeof(a)::text || ' ' || a::text $$";
    for (name, decl) in [
        ("vin", "integer[]"),
        ("vte", "text[]"),
        ("van", "anyarray"),
        ("vac", "anycompatiblearray"),
        ("vfl", "float8[]"),
    ] {
        ok(
            &mut s,
            &format!("create function {name}(variadic a {decl}) returns text {body}"),
        );
    }
    for (sql, want) in [
        ("select vin('3', '4')", "integer[] {3,4}"),
        ("select vin(1, null)", "integer[] {1,NULL}"),
        ("select vin(1::smallint, 2)", "integer[] {1,2}"),
        ("select van(1, null)", "integer[] {1,NULL}"),
        ("select van(1, 2)", "integer[] {1,2}"),
        ("select vac(1, 2.5, 3::bigint)", "numeric[] {1,2.5,3}"),
        ("select vac(1.5::real, 2)", "real[] {1.5,2}"),
        ("select vac(true, false)", "boolean[] {t,f}"),
        ("select vte('a', 'b')", "text[] {a,b}"),
    ] {
        assert_eq!(ok(&mut s, sql), [want], "{sql}");
    }
    assert_eq!(
        ok(&mut s, "select vfl(1, 2.5, 3::real)"),
        ["double precision[] {1,2.5,3}"]
    );
    for (sql, want) in [
        (
            "select vin(1, 2.5)",
            "42883 function vin(integer, numeric) does not exist",
        ),
        (
            "select vin(1::bigint, 2)",
            "42883 function vin(bigint, integer) does not exist",
        ),
        (
            "select vte(1, 2)",
            "42883 function vte(integer, integer) does not exist",
        ),
        (
            "select van(1.5, 2)",
            "42883 function van(numeric, integer) does not exist",
        ),
        (
            "select vac(1, true)",
            "42883 function vac(integer, boolean) does not exist",
        ),
        (
            "select vin('x')",
            "22P02 invalid input syntax for type integer: \"x\"",
        ),
    ] {
        assert_eq!(err_detail(&mut s, sql).0, want, "{sql}");
    }
}
