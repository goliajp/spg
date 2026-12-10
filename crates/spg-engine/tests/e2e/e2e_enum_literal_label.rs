//! An untyped string compared with an enum value is read as that enum, so a
//! string that is not one of its labels is refused before any row, wherever
//! the enum comes from: a cast, a column, an aggregate or a subquery.
//! Answers measured on PostgreSQL 18.6.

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

fn setup() -> Engine {
    let mut e = Engine::new();
    ok(&mut e, "CREATE SCHEMA s3");
    ok(&mut e, "CREATE TYPE s3.text AS ENUM ('a','b')");
    ok(&mut e, "CREATE TYPE mood AS ENUM ('sad','ok','happy')");
    ok(&mut e, "CREATE TABLE t (m mood, n int)");
    ok(
        &mut e,
        "INSERT INTO t VALUES ('sad',1),('ok',2),('happy',3)",
    );
    e
}

/// A domain, an array and a range over the enum, one row each.
fn wrapped(e: &mut Engine) {
    ok(e, "CREATE DOMAIN dm AS mood");
    ok(e, "CREATE TYPE mr AS RANGE (subtype = mood)");
    ok(e, "CREATE TABLE td (d dm, a mood[], r mr)");
    ok(e, "INSERT INTO td VALUES ('ok', '{sad}', '[sad,ok]')");
}

fn mismatches(e: &mut Engine, cases: &[(&str, &str)]) -> Vec<String> {
    (cases.iter())
        .filter_map(|(sql, want)| {
            let got = answer(e, sql);
            (got != *want).then(|| format!("{sql}\n  want {want}\n  got  {got}"))
        })
        .collect()
}

#[test]
fn a_string_that_is_no_label_is_refused() {
    let nope = "22P02 invalid input value for enum mood: \"nope\"";
    let cases = [
        (
            "SELECT 'a'::s3.text = 'zz'",
            "22P02 invalid input value for enum s3.text: \"zz\"",
        ),
        ("SELECT 'sad'::mood = 'nope'", nope),
        ("SELECT 'nope' = 'sad'::mood", nope),
        ("SELECT 'sad'::mood <> 'nope'", nope),
        ("SELECT 'sad'::mood < 'nope'", nope),
        ("SELECT 'sad'::mood >= 'nope'", nope),
        ("SELECT CAST('sad' AS mood) = 'nope'", nope),
        ("SELECT ('sad'::mood)::mood = 'nope'", nope),
        ("SELECT NULL::mood = 'nope'", nope),
        (
            "SELECT 'sad'::mood = 'Sad'",
            "22P02 invalid input value for enum mood: \"Sad\"",
        ),
        (
            "SELECT 'sad'::mood = ''",
            "22P02 invalid input value for enum mood: \"\"",
        ),
        ("SELECT 'sad'::mood IS DISTINCT FROM 'nope'", nope),
        ("SELECT 'sad'::mood IN ('ok','nope')", nope),
        ("SELECT 'sad'::mood BETWEEN 'sad' AND 'nope'", nope),
        (
            "SELECT CASE WHEN 'sad'::mood = 'nope' THEN 1 ELSE 0 END",
            nope,
        ),
        (
            "SELECT CASE 'sad'::mood WHEN 'nope' THEN 1 ELSE 0 END",
            nope,
        ),
        ("SELECT nullif('sad'::mood, 'nope')", nope),
        ("SELECT coalesce(NULL::mood, 'nope')", nope),
        ("SELECT greatest('sad'::mood, 'nope')", nope),
        ("SELECT (SELECT 'sad'::mood) = 'nope'", nope),
        ("SELECT m FROM t WHERE m = 'nope'", nope),
        ("SELECT m FROM t WHERE m < 'nope'", nope),
        ("SELECT m FROM t WHERE m IN ('ok','nope')", nope),
        ("SELECT m FROM t WHERE m NOT IN ('nope')", nope),
        ("SELECT m = 'nope' FROM t WHERE false", nope),
        ("SELECT CASE m WHEN 'nope' THEN 1 ELSE 0 END FROM t", nope),
        ("SELECT CASE WHEN m = 'nope' THEN 1 ELSE 0 END FROM t", nope),
        (
            "SELECT CASE WHEN n = 1 THEN 'sad'::mood ELSE 'nope' END FROM t",
            nope,
        ),
        ("SELECT max(m) = 'nope' FROM t", nope),
        ("SELECT a[1] = 'nope' FROM td", nope),
        ("SELECT a = '{nope}' FROM td", nope),
        ("SELECT '{sad}'::mood[] = '{nope}'", nope),
        ("SELECT r = '[sad,nope]' FROM td", nope),
    ];
    let mut e = setup();
    wrapped(&mut e);
    let wrong = mismatches(&mut e, &cases);
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

const DM_EQ_UNKNOWN: &str = "42883 operator does not exist: dm = unknown\nHINT:  No operator \
    matches the given name and argument types. You might need to add explicit type casts.";

#[test]
fn a_label_still_compares_in_enum_order() {
    let cases = [
        ("SELECT 'a'::s3.text = 'b'", "false"),
        ("SELECT 'b'::s3.text > 'a'", "true"),
        ("SELECT 'sad'::mood = 'ok'", "false"),
        ("SELECT 'sad'::mood = 'sad'", "true"),
        (
            "SELECT 'happy'::mood > 'sad', 'sad'::mood < 'happy', 'ok'::mood <= 'ok'",
            "true|true|true",
        ),
        ("SELECT 'sad'::mood IN ('ok','sad')", "true"),
        ("SELECT 'sad'::mood = NULL", "NULL"),
        ("SELECT m FROM t WHERE m > 'sad' ORDER BY m", "ok,happy"),
        (
            "SELECT m FROM t WHERE m IN ('ok','happy') ORDER BY m",
            "ok,happy",
        ),
        (
            "SELECT CASE m WHEN 'ok' THEN 1 ELSE 0 END FROM t ORDER BY n",
            "0,1,0",
        ),
        ("SELECT max(m) = 'happy' FROM t", "true"),
        // an array or range of the enum reads the string as its own literal
        ("SELECT '{sad}'::mood[] = '{sad}'", "true"),
        ("SELECT coalesce(a, NULL) = '{sad}' FROM td", "true"),
        ("SELECT (SELECT a) = '{sad}' FROM td", "true"),
        ("SELECT (SELECT a) = '{ok}' FROM td", "false"),
        ("SELECT greatest(a, a) = '{sad}' FROM td", "true"),
        ("SELECT max(a) = '{sad}' FROM td", "true"),
        ("SELECT a[1] = 'sad' FROM td", "true"),
        ("SELECT '[sad,ok]'::mr = '[sad,ok]'", "true"),
        ("SELECT r = '[sad,ok]' FROM td", "true"),
        ("SELECT coalesce(r, NULL) = '[sad,ok]' FROM td", "true"),
        ("SELECT coalesce(r, NULL) = '[sad,happy]' FROM td", "false"),
        ("SELECT greatest(r, r) = '[sad,ok]' FROM td", "true"),
        ("SELECT coalesce(d, NULL) = 'ok' FROM td", "true"),
        // no operator takes a domain over an enum and an untyped string
        ("SELECT 'sad'::dm = 'ok'", DM_EQ_UNKNOWN),
        ("SELECT d = 'ok' FROM td", DM_EQ_UNKNOWN),
        ("SELECT d = 'nope' FROM td", DM_EQ_UNKNOWN),
    ];
    let mut e = setup();
    wrapped(&mut e);
    let mut wrong = mismatches(&mut e, &cases);
    // the built-in text comes before a user type of the same name on the path
    ok(&mut e, "SET search_path = s3, public");
    wrong.extend(mismatches(&mut e, &[("SELECT 'a'::text = 'zz'", "false")]));
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}
