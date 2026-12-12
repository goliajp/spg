//! 9.2.0 — a call given a FROM item's whole row (`f(t)`) that no function
//! of its name takes is refused before the scan, naming the row type as
//! PostgreSQL 18.6 does: SPG said nothing over an empty table, named the
//! type `unknown`, and called a user function declared for another type
//! with the row (`onlyint(b)` answered 1). Expected values are
//! PostgreSQL 18.6's.

use crate::e2e_fk_internal_triggers_920::run;
use spg_engine::Engine;

const HINT: &str = "\nHINT:  No function matches the given name and argument types. You might need to add explicit type casts.";

#[test]
fn a_row_no_function_takes_is_refused_by_its_type() {
    let mut e = Engine::new();
    for sql in [
        "CREATE SCHEMA s9",
        "CREATE TABLE s9.t (a int)",
        "INSERT INTO s9.t VALUES (1)",
        "CREATE TABLE fa (id int, v text)",
        "INSERT INTO fa VALUES (1, 'a')",
        "CREATE TABLE fe (id int, v text)",
        "CREATE VIEW fv AS SELECT * FROM fa",
        "CREATE FUNCTION onlyint(int) RETURNS int LANGUAGE sql AS 'select 1'",
        "CREATE FUNCTION rf(fa) RETURNS int LANGUAGE sql AS 'select 1'",
        "CREATE FUNCTION rr(record) RETURNS int LANGUAGE plpgsql AS 'begin return 2; end'",
        "CREATE FUNCTION ra(anyelement) RETURNS int LANGUAGE sql AS 'select 3'",
        "CREATE FUNCTION rm(int, fa) RETURNS int LANGUAGE sql AS 'select 4'",
        "CREATE FUNCTION r2(fa, int) RETURNS int LANGUAGE sql AS 'select 5'",
    ] {
        assert_eq!(run(&mut e, sql), "", "{sql}");
    }
    let refused = |sig: &str| format!("ERROR:  42883: function {sig} does not exist{HINT}");
    for (sql, want) in [
        ("SELECT nosuch(b) FROM s9.t b", refused("nosuch(s9.t)")),
        ("SELECT nosuch(b) FROM fa b", refused("nosuch(fa)")),
        ("SELECT nosuch(b) FROM fe b", refused("nosuch(fe)")),
        (
            "SELECT nosuch(b) FROM fa b WHERE false",
            refused("nosuch(fa)"),
        ),
        (
            "SELECT nosuch(b, 1) FROM fa b",
            refused("nosuch(fa, integer)"),
        ),
        ("SELECT nosuch(fa) FROM fa", refused("nosuch(fa)")),
        ("SELECT nosuch(w) FROM fv w", refused("nosuch(fv)")),
        // a column named as the item is comes first
        ("SELECT nosuch(v) FROM fv v", refused("nosuch(text)")),
        (
            "SELECT nosuch(x) FROM (SELECT 1 AS a) x",
            refused("nosuch(record)"),
        ),
        (
            "WITH c AS (SELECT 1 AS x) SELECT nosuch(c) FROM c",
            refused("nosuch(record)"),
        ),
        ("SELECT 1 FROM fa b WHERE nosuch(b)", refused("nosuch(fa)")),
        ("SELECT upper(b) FROM fa b", refused("upper(fa)")),
        ("SELECT upper(b) FROM fe b", refused("upper(fe)")),
        ("SELECT length(b) FROM fa b", refused("length(fa)")),
        ("SELECT sum(b) FROM fa b", refused("sum(fa)")),
        ("SELECT onlyint(b) FROM fa b", refused("onlyint(fa)")),
        ("SELECT onlyint(b) FROM fe b", refused("onlyint(fe)")),
        ("SELECT rf(e) FROM fe e", refused("rf(fe)")),
        ("SELECT rm(b, 1) FROM fa b", refused("rm(fa, integer)")),
        (
            "SELECT public.nosuch(b) FROM fa b",
            refused("public.nosuch(fa)"),
        ),
        ("SELECT r2(b) FROM fa b", refused("r2(fa)")),
        ("SELECT r2(b) FROM fa b WHERE false", refused("r2(fa)")),
        // a type known only once a row is read is named when the call runs
        (
            "SELECT nosuch(b, 1 + 1) FROM fa b",
            refused("nosuch(fa, integer)"),
        ),
        (
            "SELECT nosuch(b, id + 1) FROM fa b",
            refused("nosuch(fa, integer)"),
        ),
        (
            "SELECT nosuch(j) FROM jsonb_each('{\"a\":1}') j",
            refused("nosuch(record)"),
        ),
        // what takes the row still does
        (
            "SELECT rf(b), rr(b), ra(b), rm(1, b) FROM fa b",
            "1|2|3|4".into(),
        ),
        ("SELECT count(b) FROM fa b", "1".into()),
        (
            "SELECT to_json(b), num_nulls(b) FROM fa b",
            "{\"id\":1,\"v\":\"a\"}|0".into(),
        ),
        ("SELECT max(b) FROM fa b", "(1,a)".into()),
        // a function's item is its value
        (
            "SELECT sum(abs(g)) FROM generate_series(1, 3) g",
            "6".into(),
        ),
        (
            "SELECT format('%s', b), coalesce(b, b) FROM fa b",
            "(1,a)|(1,a)".into(),
        ),
    ] {
        assert_eq!(run(&mut e, sql), want, "{sql}");
    }
}

#[test]
fn a_call_written_with_its_schema_refuses_a_row_as_the_bare_call_does() {
    let mut e = Engine::new();
    for sql in [
        "CREATE SCHEMA s9",
        "CREATE TABLE s9.t (a int)",
        "INSERT INTO s9.t VALUES (1)",
        "CREATE TABLE fa (id int, v text)",
        "INSERT INTO fa VALUES (1, 'a')",
        "CREATE TABLE fe (id int, v text)",
        "CREATE FUNCTION onlyint(int) RETURNS int LANGUAGE sql AS 'select 1'",
        "CREATE FUNCTION rf(fa) RETURNS int LANGUAGE sql AS 'select 1'",
        "CREATE FUNCTION rr(record) RETURNS int LANGUAGE plpgsql AS 'begin return 2; end'",
        "CREATE FUNCTION ra(anyelement) RETURNS int LANGUAGE sql AS 'select 3'",
        "CREATE FUNCTION rm(int, fa) RETURNS int LANGUAGE sql AS 'select 4'",
        "CREATE FUNCTION r2(fa, int) RETURNS int LANGUAGE sql AS 'select 5'",
        "CREATE SCHEMA s2",
        "CREATE FUNCTION s2.ov(int) RETURNS text LANGUAGE sql AS $$select 'int'$$",
        "CREATE FUNCTION s2.ov(fa) RETURNS text LANGUAGE sql AS $$select 'fa'$$",
        "CREATE FUNCTION s2.ov2(int) RETURNS text LANGUAGE sql AS $$select 'int'$$",
        "CREATE FUNCTION s2.ov2(text) RETURNS text LANGUAGE sql AS $$select 'text'$$",
        "CREATE FUNCTION s2.only(int) RETURNS int LANGUAGE sql AS 'select 1'",
        "CREATE FUNCTION s9.f(s9.t) RETURNS int LANGUAGE sql AS 'select 6'",
        "CREATE FUNCTION s9.g(record) RETURNS int LANGUAGE plpgsql AS 'begin return 7; end'",
        "CREATE FUNCTION s9.h(anyelement) RETURNS int LANGUAGE sql AS 'select 8'",
    ] {
        assert_eq!(run(&mut e, sql), "", "{sql}");
    }
    let refused = |sig: &str| format!("ERROR:  42883: function {sig} does not exist{HINT}");
    for (sql, want) in [
        (
            "SELECT public.onlyint(b) FROM fa b",
            refused("public.onlyint(fa)"),
        ),
        (
            "SELECT public.onlyint(b) FROM fe b",
            refused("public.onlyint(fe)"),
        ),
        (
            "SELECT public.onlyint(b) FROM fa b WHERE false",
            refused("public.onlyint(fa)"),
        ),
        (
            "SELECT public.onlyint(b) FROM s9.t b",
            refused("public.onlyint(s9.t)"),
        ),
        ("SELECT public.rf(e) FROM fe e", refused("public.rf(fe)")),
        (
            "SELECT public.rm(b, 1) FROM fa b",
            refused("public.rm(fa, integer)"),
        ),
        ("SELECT public.r2(b) FROM fa b", refused("public.r2(fa)")),
        ("SELECT s2.ov(e) FROM fe e", refused("s2.ov(fe)")),
        ("SELECT s2.ov2(b) FROM fa b", refused("s2.ov2(fa)")),
        ("SELECT s2.only(b) FROM fa b", refused("s2.only(fa)")),
        ("SELECT s9.f(b) FROM fa b", refused("s9.f(fa)")),
        ("SELECT s9.nosuch(b) FROM fa b", refused("s9.nosuch(fa)")),
        (
            "SELECT pg_catalog.upper(b) FROM fa b",
            refused("pg_catalog.upper(fa)"),
        ),
        (
            "SELECT pg_catalog.lower(b) FROM fa b",
            refused("pg_catalog.lower(fa)"),
        ),
        (
            "SELECT pg_catalog.length(b) FROM fa b",
            refused("pg_catalog.length(fa)"),
        ),
        (
            "SELECT pg_catalog.sum(b) FROM fa b",
            refused("pg_catalog.sum(fa)"),
        ),
        (
            "SELECT pg_catalog.nosuch(b) FROM fa b",
            refused("pg_catalog.nosuch(fa)"),
        ),
        // what takes the row still does, by whichever schema it is written
        (
            "SELECT public.rf(b), public.rr(b), public.ra(b), public.rm(1, b) FROM fa b",
            "1|2|3|4".into(),
        ),
        ("SELECT s9.f(b) FROM s9.t b", "6".into()),
        (
            "SELECT s9.g(b), s9.g(x), s9.h(b) FROM fa b, s9.t x",
            "7|7|8".into(),
        ),
        ("SELECT pg_catalog.count(b) FROM fa b", "1".into()),
        ("SELECT pg_catalog.max(b) FROM fa b", "(1,a)".into()),
        (
            "SELECT pg_catalog.to_json(b), pg_catalog.num_nulls(b) FROM fa b",
            "{\"id\":1,\"v\":\"a\"}|0".into(),
        ),
        (
            "SELECT pg_catalog.row_to_json(b), pg_catalog.format('%s', b) FROM fa b",
            "{\"id\":1,\"v\":\"a\"}|(1,a)".into(),
        ),
        (
            "SELECT pg_catalog.pg_typeof(b), pg_catalog.num_nonnulls(b, 1) FROM fa b",
            "fa|2".into(),
        ),
        // the path decides a bare call; a written schema decides alone
        ("SET search_path = s2, public", String::new()),
        ("SELECT ov2(b) FROM fa b", refused("ov2(fa)")),
        ("SELECT public.ov(b) FROM fa b", refused("public.ov(fa)")),
    ] {
        assert_eq!(run(&mut e, sql), want, "{sql}");
    }
}

#[test]
fn a_row_fills_a_defaulted_named_or_variadic_parameter_by_any_spelling() {
    let mut e = Engine::new();
    for sql in [
        "CREATE TABLE fa (id int, v text)",
        "INSERT INTO fa VALUES (1, 'a')",
        "CREATE TABLE fe (id int, v text)",
        "INSERT INTO fe VALUES (2, 'e')",
        "CREATE FUNCTION fd(r fa, n int DEFAULT 1) RETURNS int LANGUAGE sql AS 'select 10 + n'",
        "CREATE FUNCTION fdd(r fa DEFAULT NULL, n int DEFAULT 2) RETURNS int LANGUAGE sql \
         AS 'select 20 + n'",
        "CREATE FUNCTION onlyd(n int, m int DEFAULT 1) RETURNS int LANGUAGE sql AS 'select 1'",
        "CREATE FUNCTION fv(VARIADIC r fa[]) RETURNS int LANGUAGE sql AS 'select cardinality(r)'",
        "CREATE FUNCTION fi(n int, VARIADIC r fa[]) RETURNS int LANGUAGE sql \
         AS 'select 100 + n + cardinality(r)'",
    ] {
        assert_eq!(run(&mut e, sql), "", "{sql}");
    }
    let refused = |sig: &str| format!("ERROR:  42883: function {sig} does not exist{HINT}");
    for (sql, want) in [
        ("SELECT fd(b) FROM fa b", "11".into()),
        ("SELECT public.fd(b) FROM fa b", "11".into()),
        ("SELECT fd(b, 5) FROM fa b", "15".into()),
        ("SELECT public.fd(b, 5) FROM fa b", "15".into()),
        ("SELECT fd(e) FROM fe e", refused("fd(fe)")),
        ("SELECT public.fd(e) FROM fe e", refused("public.fd(fe)")),
        ("SELECT fdd(b) FROM fa b", "22".into()),
        ("SELECT public.fdd(b) FROM fa b", "22".into()),
        ("SELECT onlyd(b) FROM fa b", refused("onlyd(fa)")),
        (
            "SELECT public.onlyd(b) FROM fa b",
            refused("public.onlyd(fa)"),
        ),
        (
            "SELECT onlyd(1, b) FROM fa b",
            refused("onlyd(integer, fa)"),
        ),
        // a named argument fills the parameter of its name
        ("SELECT fd(r => b) FROM fa b", "11".into()),
        ("SELECT public.fd(r => b) FROM fa b", "11".into()),
        ("SELECT public.fd(n => 3, r => b) FROM fa b", "13".into()),
        ("SELECT fd(b, n => 4) FROM fa b", "14".into()),
        (
            "SELECT public.fd(r => e) FROM fe e",
            refused("public.fd(r => fe)"),
        ),
        (
            "SELECT public.fd(n => b) FROM fa b",
            refused("public.fd(n => fa)"),
        ),
        // a VARIADIC array's element takes each row past the fixed ones
        ("SELECT fv(b) FROM fa b", "1".into()),
        ("SELECT public.fv(b) FROM fa b", "1".into()),
        ("SELECT fv(b, b) FROM fa b", "2".into()),
        ("SELECT public.fv(b, b) FROM fa b", "2".into()),
        ("SELECT fv(e) FROM fe e", refused("fv(fe)")),
        ("SELECT public.fv(e) FROM fe e", refused("public.fv(fe)")),
        ("SELECT fi(1, b) FROM fa b", "102".into()),
        ("SELECT public.fi(1, b, b) FROM fa b", "103".into()),
        ("SELECT public.fi(b) FROM fa b", refused("public.fi(fa)")),
        ("SELECT fv(VARIADIC ARRAY[b]) FROM fa b", "1".into()),
        ("SELECT public.fv(VARIADIC ARRAY[b]) FROM fa b", "1".into()),
    ] {
        assert_eq!(run(&mut e, sql), want, "{sql}");
    }
}

#[test]
fn a_schema_an_extension_went_into_names_itself_in_a_refusal() {
    let mut e = Engine::new();
    for sql in [
        "CREATE EXTENSION hstore",
        "CREATE TABLE fa (id int, v text)",
        "INSERT INTO fa VALUES (1, 'a')",
    ] {
        assert_eq!(run(&mut e, sql), "", "{sql}");
    }
    let refused = |sig: &str| format!("ERROR:  42883: function {sig} does not exist{HINT}");
    for (sql, want) in [
        ("SELECT public.sum(b) FROM fa b", refused("public.sum(fa)")),
        (
            "SELECT public.upper(b) FROM fa b",
            refused("public.upper(fa)"),
        ),
        (
            "SELECT public.nosuch(b) FROM fa b",
            refused("public.nosuch(fa)"),
        ),
        (
            "SELECT public.count(b) FROM fa b",
            refused("public.count(fa)"),
        ),
    ] {
        assert_eq!(run(&mut e, sql), want, "{sql}");
    }
}
