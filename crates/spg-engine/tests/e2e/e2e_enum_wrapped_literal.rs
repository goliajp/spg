//! An untyped string beside a domain, an array or a range over an enum,
//! reached through a call, a CASE or a subquery, is read as PostgreSQL 18.6
//! reads it there: as the enum, as an array or a range of its labels, or
//! not at all where the domain, which has no comparison, survives.

use spg_engine::{Engine, QueryResult};

fn ok(e: &mut Engine, sql: &str) {
    e.execute(sql).unwrap_or_else(|x| panic!("{sql}: {x:?}"));
}

fn answer(e: &mut Engine, sql: &str) -> String {
    match e.execute(sql) {
        Ok(QueryResult::Rows { rows, .. }) => rows
            .iter()
            .map(|r| {
                (r.values.iter())
                    .map(spg_engine::eval::value_to_text)
                    .collect::<Vec<_>>()
                    .join("|")
            })
            .collect::<Vec<_>>()
            .join(","),
        Ok(other) => format!("{other:?}"),
        Err(err) => {
            let (code, msg) = spg_engine::sqlstate::error_to_wire(&err);
            format!("{code} {msg}")
        }
    }
}

/// An enum with a domain, an array and a range over it, one row each.
fn setup() -> Engine {
    let mut e = Engine::new();
    ok(&mut e, "CREATE TYPE mood AS ENUM ('sad','ok','happy')");
    ok(&mut e, "CREATE DOMAIN dm AS mood");
    ok(&mut e, "CREATE TYPE mr AS RANGE (subtype = mood)");
    ok(&mut e, "CREATE TABLE td (d dm, a mood[], r mr)");
    ok(&mut e, "INSERT INTO td VALUES ('ok', '{sad}', '[sad,ok]')");
    e
}

fn mismatches(e: &mut Engine, cases: &[(&str, &str)]) -> Vec<String> {
    (cases.iter())
        .filter_map(|(sql, want)| {
            let got = answer(e, sql);
            (got != *want).then(|| format!("{sql}\n  want {want}\n  got  {got}"))
        })
        .collect()
}

/// `coalesce`, `greatest`, `least` and CASE keep a domain over the enum
/// only when every arm is of it; a NULL arm or a missing ELSE makes them
/// the enum, which reads a string as one of its labels. A subquery keeps
/// the domain, which has no comparison.
#[test]
fn a_domain_over_the_enum_is_its_enum_only_where_arms_differ() {
    let nope = "22P02 invalid input value for enum mood: \"nope\"";
    let no_op = |op: &str, r: &str| {
        format!(
            "42883 operator does not exist: dm {op} {r}\nHINT:  No operator matches the given \
             name and argument types. You might need to add explicit type casts."
        )
    };
    let eq = no_op("=", "unknown");
    let cases = [
        ("SELECT coalesce(d, NULL) = 'nope' FROM td", nope.into()),
        (
            "SELECT coalesce(d, NULL) = 'nope' FROM td WHERE false",
            nope.into(),
        ),
        ("SELECT greatest(d, NULL) = 'nope' FROM td", nope.into()),
        (
            "SELECT CASE WHEN true THEN d END = 'nope' FROM td",
            nope.into(),
        ),
        ("SELECT coalesce(d, NULL) = 'ok' FROM td", "true".into()),
        ("SELECT coalesce(d, NULL) < 'happy' FROM td", "true".into()),
        ("SELECT (SELECT d) = 'ok' FROM td", eq.clone()),
        ("SELECT (SELECT d) = 'nope' FROM td", eq.clone()),
        ("SELECT (SELECT d FROM td) = 'ok'", eq.clone()),
        ("SELECT (SELECT 'ok'::dm) = 'ok'", eq.clone()),
        ("SELECT (SELECT d) IN ('ok') FROM td", eq.clone()),
        (
            "SELECT (SELECT d) IS DISTINCT FROM 'ok' FROM td",
            eq.clone(),
        ),
        ("SELECT (SELECT d) < 'ok' FROM td", no_op("<", "unknown")),
        ("SELECT (SELECT d) = 'ok'::mood FROM td", no_op("=", "mood")),
        ("SELECT coalesce(d, d) = 'ok' FROM td", eq.clone()),
        ("SELECT greatest(d, d) = 'nope' FROM td", eq.clone()),
        (
            "SELECT CASE WHEN true THEN d ELSE d END = 'ok' FROM td",
            eq.clone(),
        ),
        ("SELECT nullif(d, 'ok') FROM td", eq.clone()),
        ("SELECT (SELECT d) FROM td", "ok".into()),
        (
            "SELECT pg_typeof(coalesce(d, NULL)), pg_typeof(coalesce(d, d)), \
             pg_typeof(greatest(d, NULL)), pg_typeof(greatest(d, d)) FROM td",
            "mood|dm|mood|dm".into(),
        ),
        (
            "SELECT pg_typeof(CASE WHEN true THEN d END), \
             pg_typeof(CASE WHEN true THEN d ELSE d END) FROM td",
            "mood|dm".into(),
        ),
    ];
    let cases: Vec<(&str, &str)> = cases.iter().map(|(s, w)| (*s, w.as_str())).collect();
    let mut e = setup();
    let wrong = mismatches(&mut e, &cases);
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// Beside an array of the enum that is no column, a string is an array
/// literal of its labels, refused before any row when one is not.
#[test]
fn an_array_of_the_enum_reads_an_array_of_labels() {
    let nope = "22P02 invalid input value for enum mood: \"nope\"";
    let cases = [
        ("SELECT coalesce(a, NULL) = '{nope}' FROM td", nope),
        (
            "SELECT coalesce(a, NULL) = '{nope}' FROM td WHERE false",
            nope,
        ),
        ("SELECT coalesce(a, a) = '{nope}' FROM td", nope),
        ("SELECT greatest(a, a) = '{nope}' FROM td", nope),
        ("SELECT (SELECT a) = '{nope}' FROM td", nope),
        ("SELECT (SELECT a) = '{sad,NULL,nope}' FROM td", nope),
        ("SELECT max(a) = '{nope}' FROM td", nope),
        ("SELECT a = '{nope}' FROM td WHERE false", nope),
        ("SELECT coalesce(a, NULL) = '{sad}' FROM td", "true"),
        ("SELECT (SELECT a) = '{ok}' FROM td", "false"),
        ("SELECT pg_typeof(coalesce(a, NULL)) FROM td", "mood[]"),
    ];
    let mut e = setup();
    let wrong = mismatches(&mut e, &cases);
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// Beside a range over the enum, a string is a range whose finite bounds
/// are labels.
#[test]
fn a_range_of_the_enum_reads_its_bounds_as_labels() {
    let nope = "22P02 invalid input value for enum mood: \"nope\"";
    let cases = [
        ("SELECT '[sad,ok]'::mr = '[sad,nope]'", nope),
        ("SELECT '[sad,ok]'::mr = '[nope,ok]'", nope),
        ("SELECT '[sad,ok]'::mr < '[sad,nope]'", nope),
        ("SELECT '[sad,ok]'::mr IS DISTINCT FROM '[sad,nope]'", nope),
        ("SELECT coalesce(r, NULL) = '[sad,nope]' FROM td", nope),
        (
            "SELECT coalesce(r, NULL) = '[sad,nope]' FROM td WHERE false",
            nope,
        ),
        ("SELECT '[sad,ok]'::mr = '[sad,ok]'", "true"),
        ("SELECT '[sad,ok]'::mr = '[sad,)'", "false"),
        ("SELECT '[sad,ok]'::mr = 'empty'", "false"),
        (
            "SELECT '[sad,ok]'::mr = 'garbage'",
            "22P02 malformed range literal: \"garbage\"\nDETAIL:  Missing left parenthesis or \
             bracket.",
        ),
        // byte 5 falls inside a character: read as text, not sliced
        (
            "SELECT '[sad,ok]'::mr = 'ééé'",
            "22P02 malformed range literal: \"ééé\"\nDETAIL:  Missing left parenthesis or \
             bracket.",
        ),
        ("SELECT (SELECT r FROM td) = '[sad,nope]'", nope),
        // no max takes a range, which PostgreSQL says before reading the string
        (
            "SELECT max(r) = '[sad,nope]' FROM td",
            "42883 function max(mr) does not exist\nHINT:  No function matches the given name \
             and argument types. You might need to add explicit type casts.",
        ),
        ("SELECT coalesce(r, NULL) = '[sad,happy]' FROM td", "false"),
    ];
    let mut e = setup();
    let wrong = mismatches(&mut e, &cases);
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// A subquery reading an outer column of a range over the enum gets the
/// row's range, of its type.
#[test]
fn a_subquery_reads_an_outer_range_of_the_enum() {
    let nope = "22P02 invalid input value for enum mood: \"nope\"";
    let cases = [
        ("SELECT (SELECT r) FROM td", "[sad,ok]"),
        ("SELECT (SELECT r) = '[sad,ok]'::mr FROM td", "true"),
        ("SELECT (SELECT td.r) = '[sad,ok]' FROM td", "true"),
        ("SELECT (SELECT r) = '[sad,ok]' FROM td", "true"),
        ("SELECT (SELECT r) < '[sad,happy]' FROM td", "true"),
        ("SELECT (SELECT r) = '[sad,nope]' FROM td", nope),
        ("SELECT pg_typeof((SELECT r)) FROM td", "mr"),
        (
            "SELECT x FROM (SELECT (SELECT r) AS x FROM td) s",
            "[sad,ok]",
        ),
    ];
    let mut e = setup();
    let mut wrong = mismatches(&mut e, &cases);
    ok(&mut e, "INSERT INTO td VALUES ('sad', '{}', NULL)");
    let null = "SELECT count(*) FROM td WHERE (SELECT r) IS NULL";
    wrong.extend(mismatches(&mut e, &[(null, "1")]));
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

const NOPE: &str = "22P02 invalid input value for enum mood: \"nope\"";

/// A subquery over a table answering a call or CASE whose arms are not all
/// of the domain answers the enum, which reads a string as its label; the
/// array of a value that is an array is of that same array type.
#[test]
fn a_subquery_or_array_takes_the_type_its_arms_give() {
    let eq = "42883 operator does not exist: dm = unknown\nHINT:  No operator matches the given \
              name and argument types. You might need to add explicit type casts.";
    let cases = [
        ("SELECT (SELECT coalesce(d, NULL) FROM td) = 'ok'", "true"),
        (
            "SELECT (SELECT CASE WHEN true THEN d END FROM td) = 'ok'",
            "true",
        ),
        ("SELECT (SELECT coalesce(d, NULL) FROM td) = 'nope'", NOPE),
        ("SELECT (SELECT coalesce(d, d) FROM td) = 'ok'", eq),
        ("SELECT (SELECT d FROM td) = 'ok'", eq),
        (
            "SELECT pg_typeof((SELECT coalesce(d, NULL) FROM td))",
            "mood",
        ),
        ("SELECT (SELECT a FROM td) = '{sad}'", "true"),
        ("SELECT (SELECT a FROM td) = '{nope}'", NOPE),
        ("SELECT pg_typeof(ARRAY[a]) FROM td", "mood[]"),
        ("SELECT pg_typeof(ARRAY[d]) FROM td", "dm[]"),
        (
            "SELECT pg_typeof(ARRAY[coalesce(a, NULL)]) FROM td",
            "mood[]",
        ),
        (
            "SELECT max(r) OVER () = '[sad,nope]' FROM td",
            "42883 function max(mr) does not exist\nHINT:  No function matches the given name \
             and argument types. You might need to add explicit type casts.",
        ),
    ];
    let mut e = setup();
    ok(&mut e, "CREATE DOMAIN dma AS mood[]");
    // a row of no x: the type comes from the column, not its value
    ok(&mut e, "CREATE TABLE tx (x dma)");
    let mut wrong = mismatches(&mut e, &cases);
    wrong.extend(mismatches(
        &mut e,
        &[
            (
                "SELECT pg_typeof(coalesce(x, x)) FROM td LEFT JOIN tx ON false",
                "dma",
            ),
            (
                "SELECT pg_typeof(coalesce(x, NULL)) FROM td LEFT JOIN tx ON false",
                "mood[]",
            ),
            (
                "SELECT (coalesce(x, x) = '{ok}') IS NULL FROM td LEFT JOIN tx ON false",
                "true",
            ),
            (
                "SELECT coalesce(x, x) = '{nope}' FROM td LEFT JOIN tx ON false",
                NOPE,
            ),
            ("SELECT x = '{nope}' FROM td LEFT JOIN tx ON false", NOPE),
            (
                "SELECT (x = '{ok}') IS NULL FROM td LEFT JOIN tx ON false",
                "true",
            ),
            (
                "SELECT pg_typeof(ARRAY[x]) FROM td LEFT JOIN tx ON false",
                "dma[]",
            ),
        ],
    ));
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// An outer range of the enum reaches a subquery as itself: labels that
/// need quoting survive, and a search path finding another type of the
/// name does not change its type.
#[test]
fn an_outer_range_reaches_a_subquery_whatever_its_labels_and_the_path() {
    let mut e = setup();
    ok(
        &mut e,
        "CREATE TYPE odd AS ENUM ('a,b', 'q\"x', 'b\\s', 'sp ace')",
    );
    ok(&mut e, "CREATE TYPE oddr AS RANGE (subtype = odd)");
    ok(&mut e, "CREATE TABLE tq (n int, r oddr)");
    let rows = r#"INSERT INTO tq VALUES (1, '["a,b","q\"x"]'), (2, '["b\\s","sp ace"]')"#;
    ok(&mut e, rows);
    let both = r#"["a,b","q""x"],["b\\s","sp ace"]"#;
    let cases = [
        ("SELECT r FROM tq ORDER BY n", both),
        ("SELECT (SELECT r) FROM tq ORDER BY n", both),
        ("SELECT (SELECT r) = r FROM tq ORDER BY n", "true,true"),
        (
            r#"SELECT (SELECT r) = '["a,b","q\"x"]' FROM tq ORDER BY n"#,
            "true,false",
        ),
        (
            r#"SELECT '["a,b","q""x"]'::oddr = r FROM tq ORDER BY n"#,
            "true,false",
        ),
        (
            r#"SELECT '[a\,b,q""x]'::oddr"#,
            "22P02 invalid input value for enum odd: \"qx\"",
        ),
    ];
    let mut wrong = mismatches(&mut e, &cases);
    ok(&mut e, "CREATE SCHEMA s");
    ok(&mut e, "CREATE TYPE s.mr AS RANGE (subtype = int4)");
    ok(&mut e, "SET search_path = s");
    wrong.extend(mismatches(
        &mut e,
        &[
            ("SELECT (SELECT r) FROM public.td", "[sad,ok]"),
            ("SELECT pg_typeof((SELECT r)) FROM public.td", "public.mr"),
            ("SELECT (SELECT r) = '[sad,ok]' FROM public.td", "true"),
        ],
    ));
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}
