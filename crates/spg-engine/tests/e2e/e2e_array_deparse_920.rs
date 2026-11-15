//! An `ARRAY[…]` in a stored view is written as PostgreSQL 18.6 writes it:
//! the array takes its elements' common type and each element is written
//! at that type (`ARRAY['a'::text, 'b'::text]`, `ARRAY[(1)::numeric, 2.5]`),
//! and an array passed as VARIADIC is cast as a whole to the parameter's
//! type where its own is another (`VARIADIC (ARRAY[b])::numeric[]`). An
//! oid that names no type is a regtype shown as its number. Expected texts
//! are from live PG.

use spg_engine::{Engine, QueryResult};

fn one(e: &mut Engine, sql: &str) -> String {
    match e
        .execute(sql)
        .unwrap_or_else(|err| panic!("{sql}: {err:?}"))
    {
        QueryResult::Rows { rows, .. } => match &rows[0].values[0] {
            spg_storage::Value::Text(s) => s.to_string(),
            other => panic!("{sql}: expected Text, got {other:?}"),
        },
        other => panic!("{sql}: expected Rows, got {other:?}"),
    }
}

fn run(e: &mut Engine, sql: &str) {
    e.execute(sql)
        .unwrap_or_else(|err| panic!("{sql}: {err:?}"));
}

#[test]
fn an_array_constructor_is_written_at_its_element_type() {
    let mut e = Engine::new();
    run(&mut e, "CREATE TABLE vt (a text, b int, arr text[])");
    run(
        &mut e,
        "CREATE VIEW va AS SELECT array['a', 'b'] AS x1, array[1, null] AS x2, array[a, 'z'] AS x3, \
         array[1, 2.5] AS x4, array[b] AS x5, array[null, 'q'] AS x6, array['1', 2] AS x7 FROM vt",
    );
    assert_eq!(
        one(&mut e, "SELECT pg_get_viewdef('va'::regclass)"),
        " SELECT ARRAY['a'::text, 'b'::text] AS x1,\n    ARRAY[1, NULL::integer] AS x2,\n    \
         ARRAY[a, 'z'::text] AS x3,\n    ARRAY[(1)::numeric, 2.5] AS x4,\n    ARRAY[b] AS x5,\n    \
         ARRAY[NULL::text, 'q'::text] AS x6,\n    ARRAY[1, 2] AS x7\n   FROM vt;"
    );
}

#[test]
fn a_variadic_array_is_cast_to_the_parameter_type() {
    let mut e = Engine::new();
    run(&mut e, "CREATE TABLE vt (a text, b int, arr text[])");
    run(
        &mut e,
        "CREATE FUNCTION vf(VARIADIC text[]) RETURNS int LANGUAGE sql AS 'select array_length($1, 1)'",
    );
    run(
        &mut e,
        "CREATE FUNCTION vn(p int, VARIADIC numeric[]) RETURNS int LANGUAGE sql AS 'select array_length($2, 1)'",
    );
    run(
        &mut e,
        "CREATE VIEW v1 AS SELECT vf(variadic arr) AS x1, vf(variadic array[a, 'z']) AS x2, \
         vn(1, variadic array[1, 2.5]) AS x3, vn(b, variadic array[b]) AS x4, vn(1, 2, 3) AS x5, \
         vf(variadic array['x', 'y']) AS x6, concat_ws(',', variadic array['a', 'b']) AS c1, \
         num_nulls(variadic array[1, null]) AS c3 FROM vt",
    );
    assert_eq!(
        one(&mut e, "SELECT pg_get_viewdef('v1'::regclass)"),
        " SELECT vf(VARIADIC arr) AS x1,\n    vf(VARIADIC ARRAY[a, 'z'::text]) AS x2,\n    \
         vn(1, VARIADIC ARRAY[(1)::numeric, 2.5]) AS x3,\n    vn(b, VARIADIC (ARRAY[b])::numeric[]) AS x4,\n    \
         vn(1, VARIADIC ARRAY[(2)::numeric, (3)::numeric]) AS x5,\n    \
         vf(VARIADIC ARRAY['x'::text, 'y'::text]) AS x6,\n    \
         concat_ws(','::text, VARIADIC ARRAY['a'::text, 'b'::text]) AS c1,\n    \
         num_nulls(VARIADIC ARRAY[1, NULL::integer]) AS c3\n   FROM vt;"
    );
}

#[test]
fn an_oid_naming_no_type_is_a_regtype_of_its_number() {
    let mut e = Engine::new();
    assert_eq!(
        one(&mut e, "SELECT ('1 2'::oidvector::regtype[])::text"),
        "[0:1]={1,2}"
    );
    assert_eq!(one(&mut e, "SELECT pg_typeof(1::regtype)::text"), "regtype");
    assert_eq!(
        one(&mut e, "SELECT (array[1, 2]::oid[]::regtype[])::text"),
        "{1,2}"
    );
}
