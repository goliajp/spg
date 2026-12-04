//! 9.2.0 — a string literal compared with or concatenated to a user
//! function's result in a CHECK is written with the type the operator takes
//! it as, the function's return type: PostgreSQL 18.6 prints
//! `(uf(t) <> 'bad'::text)` and `pg_dump` copies that text. The literal was
//! printed bare, as nothing typed the call it met.

use spg_engine::{Engine, QueryResult};
use spg_storage::Value;

fn rows(e: &mut Engine, sql: &str) -> Vec<String> {
    match e.execute(sql) {
        Ok(QueryResult::Rows { rows, .. }) => rows
            .iter()
            .map(|r| match &r.values[0] {
                Value::Text(s) => s.to_string(),
                other => panic!("{sql}: {other:?}"),
            })
            .collect(),
        other => panic!("{sql}: {other:?}"),
    }
}

fn ok(e: &mut Engine, sql: &str) {
    e.execute(sql)
        .unwrap_or_else(|err| panic!("{sql}: {err:?}"));
}

#[test]
fn a_literal_beside_a_user_function_is_typed_as_its_result() {
    let mut e = Engine::new();
    ok(
        &mut e,
        "CREATE FUNCTION uf(text) RETURNS text LANGUAGE sql IMMUTABLE AS 'select $1'",
    );
    ok(
        &mut e,
        "CREATE FUNCTION nf(int) RETURNS numeric LANGUAGE sql IMMUTABLE AS 'select $1::numeric'",
    );
    ok(
        &mut e,
        "CREATE TABLE yt (t text, n int, CHECK (uf(t) <> 'bad'), \
         CHECK (uf(t) = 'x' OR uf('lit') <> t), CHECK (t <> uf('k') || 'z'), \
         CHECK (nf(n) > '1.5'))",
    );
    let want = [
        "CHECK ((uf(t) <> 'bad'::text))",
        "CHECK (((uf(t) = 'x'::text) OR (uf('lit'::text) <> t)))",
        "CHECK ((t <> (uf('k'::text) || 'z'::text)))",
        "CHECK ((nf(n) > 1.5))",
    ];
    let defs = "SELECT pg_get_constraintdef(oid) FROM pg_constraint \
                WHERE conrelid = 'yt'::regclass ORDER BY oid";
    assert_eq!(rows(&mut e, defs), want);
    // the stored expression reads back the same
    let bins = "SELECT pg_get_expr(conbin, conrelid) FROM pg_constraint \
                WHERE conrelid = 'yt'::regclass ORDER BY oid";
    let unwrapped: Vec<&str> = want
        .iter()
        .map(|w| &w["CHECK (".len()..w.len() - 1])
        .collect();
    assert_eq!(rows(&mut e, bins), unwrapped);
    // a function in a schema the path leaves out is written qualified, its literal typed the same
    ok(&mut e, "CREATE SCHEMA s");
    ok(
        &mut e,
        "CREATE FUNCTION s.chkfun(text) RETURNS text LANGUAGE sql IMMUTABLE AS 'select $1'",
    );
    ok(&mut e, "SET search_path = s, public");
    ok(
        &mut e,
        "CREATE TABLE s.funcheck (t text CONSTRAINT fn_ok CHECK (chkfun(t) <> 'x'))",
    );
    ok(&mut e, "RESET search_path");
    assert_eq!(
        rows(
            &mut e,
            "SELECT pg_get_constraintdef(oid) FROM pg_constraint WHERE conname = 'fn_ok'"
        ),
        ["CHECK ((s.chkfun(t) <> 'x'::text))"]
    );
}

// beside an overloaded function, the literal takes the type of the overload the call reaches:
// an integer one coerces it to a number, as PostgreSQL 18.6 prints
#[test]
fn a_literal_beside_an_overload_takes_that_overloads_result() {
    let mut e = Engine::new();
    ok(
        &mut e,
        "CREATE FUNCTION f(int) RETURNS int LANGUAGE sql IMMUTABLE AS 'select $1'",
    );
    ok(
        &mut e,
        "CREATE FUNCTION f(text) RETURNS text LANGUAGE sql IMMUTABLE AS 'select $1'",
    );
    ok(
        &mut e,
        "CREATE TABLE ot (s text, n int, CHECK (f('a') <> 'x'), CHECK (f(s) <> 'y'), \
         CHECK (f(n) <> '3'), CHECK (f(length(s)) <> '4'), CHECK (f(n + 1) <> '5'), \
         CHECK (f(s::int) <> '6'), CHECK (f(lower(s)) || 'k' <> 'g'))",
    );
    let want = [
        "CHECK ((f('a'::text) <> 'x'::text))",
        "CHECK ((f(s) <> 'y'::text))",
        "CHECK ((f(n) <> 3))",
        "CHECK ((f(length(s)) <> 4))",
        "CHECK ((f((n + 1)) <> 5))",
        "CHECK ((f((s)::integer) <> 6))",
        "CHECK (((f(lower(s)) || 'k'::text) <> 'g'::text))",
    ];
    let defs = "SELECT pg_get_constraintdef(oid) FROM pg_constraint \
                WHERE conrelid = 'ot'::regclass ORDER BY oid";
    assert_eq!(rows(&mut e, defs), want);
}

// a row type's column reaches the overload taking that row type, whose result types the literal
// as PostgreSQL 18.6 prints it; where SPG cannot tell which overload a call reaches and they
// return different types, the literal stays untyped (PostgreSQL writes `'x'::text` and reads the
// untyped one back the same), never typed as the first overload's result (`'x'::integer`, which
// a restore refuses)
#[test]
fn a_literal_beside_an_unreached_overload_is_not_typed_by_another() {
    let mut e = Engine::new();
    ok(&mut e, "CREATE TYPE comp AS (a int, b text)");
    ok(
        &mut e,
        "CREATE FUNCTION f(int) RETURNS int LANGUAGE sql IMMUTABLE AS 'select $1'",
    );
    ok(
        &mut e,
        "CREATE FUNCTION f(comp) RETURNS text LANGUAGE sql IMMUTABLE AS 'select ($1).b'",
    );
    ok(
        &mut e,
        "CREATE FUNCTION h(int) RETURNS int LANGUAGE sql IMMUTABLE AS 'select $1'",
    );
    ok(
        &mut e,
        "CREATE FUNCTION h(text) RETURNS text LANGUAGE sql IMMUTABLE AS 'select $1'",
    );
    ok(
        &mut e,
        "CREATE TABLE ct (c comp, s text, CHECK (f(c) <> 'y'))",
    );
    // SPG does not know md5's type here, so h's overload is not told
    ok(
        &mut e,
        "ALTER TABLE ct ADD CONSTRAINT k CHECK (h(md5(s)) <> 'x')",
    );
    // a call of a fixed type around the unreached one still types its literal as PostgreSQL
    // 18.6 prints it (which also drops the cast, as it knows h(text) returns text); one that
    // hands the unreached call's result back does not
    ok(
        &mut e,
        "ALTER TABLE ct ADD CONSTRAINT m1 CHECK (length(h(md5(s))) > '3'), \
         ADD CONSTRAINT m2 CHECK (h(md5(s))::text <> 'x'), \
         ADD CONSTRAINT m3 CHECK (coalesce(h(md5(s)), 'a') <> 'x')",
    );
    // a user function taking the unreached call is left to run as the one its name has, not
    // refused as taking h's first overload's result; its own result types the literal
    ok(
        &mut e,
        "CREATE FUNCTION uf(text) RETURNS text LANGUAGE sql IMMUTABLE AS 'select $1'",
    );
    ok(
        &mut e,
        "CREATE FUNCTION un(text) RETURNS int LANGUAGE sql IMMUTABLE AS 'select length($1)'",
    );
    ok(
        &mut e,
        "ALTER TABLE ct ADD CONSTRAINT n1 CHECK (uf(h(md5(s))) <> 'x'), \
         ADD CONSTRAINT n2 CHECK (un(h(md5(s))) > '3')",
    );
    let defs = "SELECT pg_get_constraintdef(oid) FROM pg_constraint \
                WHERE conrelid = 'ct'::regclass ORDER BY oid";
    assert_eq!(
        rows(&mut e, defs),
        [
            "CHECK ((f(c) <> 'y'::text))",
            "CHECK ((h(md5(s)) <> 'x'))",
            "CHECK ((length(h(md5(s))) > 3))",
            "CHECK (((h(md5(s)))::text <> 'x'::text))",
            "CHECK ((COALESCE(h(md5(s)), 'a') <> 'x'))",
            "CHECK ((uf(h(md5(s))) <> 'x'::text))",
            "CHECK ((un(h(md5(s))) > 3))",
        ]
    );
    ok(&mut e, "INSERT INTO ct VALUES (ROW(1, 'x'), 'a')");
    let err = e.execute("INSERT INTO ct VALUES (ROW(1, 'y'), 'a')");
    assert!(format!("{err:?}").contains("ct_c_check"), "{err:?}");
}

// a column of an array of a row type reaches a polymorphic array parameter, as PostgreSQL 18.6
// takes it
#[test]
fn a_row_type_array_column_reaches_a_polymorphic_array_parameter() {
    let mut e = Engine::new();
    ok(&mut e, "CREATE TYPE comp AS (a int, b text)");
    ok(
        &mut e,
        "CREATE FUNCTION g(anyarray) RETURNS int LANGUAGE sql IMMUTABLE AS 'select cardinality($1)'",
    );
    ok(&mut e, "CREATE TABLE cb (cs comp[])");
    ok(
        &mut e,
        "INSERT INTO cb VALUES (ARRAY[ROW(1, 'x')::comp, ROW(2, 'y')::comp])",
    );
    assert_eq!(rows(&mut e, "SELECT g(cs)::text FROM cb"), ["2"]);
    // stored in a CHECK, the argument is kept as it is: a cast to anyarray could never run
    ok(
        &mut e,
        "CREATE TABLE ca (cs comp[], a int[], CHECK (g(cs) > 0), CHECK (g(a) > 1))",
    );
    let defs = "SELECT pg_get_constraintdef(oid) FROM pg_constraint \
                WHERE conrelid = 'ca'::regclass ORDER BY oid";
    assert_eq!(
        rows(&mut e, defs),
        ["CHECK ((g(cs) > 0))", "CHECK ((g(a) > 1))"]
    );
    ok(
        &mut e,
        "INSERT INTO ca VALUES (ARRAY[ROW(1, 'x')::comp], '{1,2}')",
    );
    let err = e.execute("INSERT INTO ca VALUES ('{}', '{1,2}')");
    assert!(format!("{err:?}").contains("ca_cs_check"), "{err:?}");
}
