//! A bare built-in type name the session's search path finds as a user type
//! first is read as that type, as PostgreSQL 18.6 reads it under
//! `search_path = s, pg_catalog`. A name the grammar spells with keywords
//! (`integer`, `json`, `varchar`) names the built-in unless it is quoted.

use spg_sql::lexer::Dialect;
use spg_sql::parser::parse_noting_placed;

fn read(sql: &str, dialect: Dialect, types: &[(&str, &str)]) -> String {
    let types: Vec<(String, String)> = (types.iter())
        .map(|(t, s)| ((*t).to_string(), (*s).to_string()))
        .collect();
    let (stmt, _) = parse_noting_placed(sql, dialect, (false, false), (&[], &types)).unwrap();
    format!("{stmt}")
}

const SHADOWED: &[(&str, &str)] = &[("text", "s"), ("int4", "s"), ("json", "s")];

#[test]
fn a_shadowed_name_reads_as_the_user_type() {
    for (sql, want) in [
        ("SELECT 'a'::text", "s.text"),
        ("SELECT CAST('a' AS text)", "s.text"),
        ("SELECT '{a}'::text[]", "s.text"),
        ("SELECT text 'a'", "s.text"),
        ("SELECT 'a'::int4", "s.int4"),
        ("SELECT 'a'::\"int4\"", "s.int4"),
        ("SELECT '{}'::\"json\"", "s.\"json\""),
        ("CREATE TABLE t (c text, d text[])", "s.text"),
        (
            "CREATE FUNCTION f(x text) RETURNS text LANGUAGE sql RETURN x",
            "s.text",
        ),
    ] {
        let got = read(sql, Dialect::PG, SHADOWED);
        assert!(got.contains(want), "{sql}: {got}");
        let plain = read(sql, Dialect::PG, &[]);
        assert!(
            !plain.contains(want),
            "{sql} without a shadowing type: {plain}"
        );
    }
}

#[test]
fn a_keyword_or_qualified_name_stays_the_built_in() {
    for sql in [
        "SELECT '1'::integer",
        "SELECT '1'::int",
        "SELECT '{}'::json",
        "SELECT json '{}'",
        "SELECT 'a'::pg_catalog.text",
        "SELECT CAST('a' AS pg_catalog.text)",
        "CREATE TABLE t (c pg_catalog.text, d integer, e json)",
    ] {
        let got = read(sql, Dialect::PG, SHADOWED);
        assert!(!got.contains("s."), "{sql}: {got}");
    }
    // MySQL has no search path
    let got = read(
        "SELECT CAST('a' AS text)",
        Dialect {
            backslash_escapes: true,
            double_quoted_identifiers: false,
            speaks_mysql: true,
            older_release: false,
        },
        SHADOWED,
    );
    assert!(!got.contains("s."), "{got}");
}
