//! `position(` bare is SQL's own `POSITION(s IN t)`, so a call of the
//! function of that name is written back with the name in quotes, in every
//! text the printer makes, FROM items included.

use crate::e2e_fk_internal_triggers_920::run;
use spg_engine::Engine;

#[test]
fn a_call_of_the_function_position_is_stored_quoted() {
    let mut e = Engine::new();
    for sql in [
        "CREATE TABLE t (a int, s text DEFAULT 'x' || \"position\"('hello', 'll'))",
        "INSERT INTO t VALUES (7, 'hello')",
        "CREATE FUNCTION position(a int, b int) RETURNS int LANGUAGE sql AS 'SELECT a * 100 + b'",
        "CREATE VIEW v_expr AS SELECT \"position\"(s, 'll') AS p FROM t",
        "CREATE VIEW v_from AS SELECT f.x AS p FROM \"position\"(7, 3) AS f(x)",
        "CREATE VIEW v_corr AS SELECT f AS p FROM t, LATERAL \"position\"(t.a, 3) AS f",
        "CREATE VIEW v_rows AS SELECT f.x AS p FROM ROWS FROM (\"position\"(7, 3)) AS f(x)",
    ] {
        e.execute(sql).unwrap_or_else(|err| panic!("{sql}: {err}"));
    }
    for (view, want) in [
        ("v_expr", "3"),
        ("v_from", "703"),
        ("v_corr", "703"),
        ("v_rows", "703"),
    ] {
        let (_, def) = (e.catalog().views_all().iter())
            .find(|(k, _)| k.ends_with(view))
            .unwrap();
        assert!(def.body.contains("\"position\"("), "{view}: {}", def.body);
        let shown = run(
            &mut e,
            &format!("SELECT pg_get_viewdef('{view}'::regclass)"),
        );
        assert!(shown.contains("\"position\"("), "{view}: {shown}");
        assert_eq!(
            run(&mut e, &format!("SELECT p FROM {view}")),
            want,
            "{view}"
        );
    }
    let shown = run(
        &mut e,
        "SELECT pg_get_expr(adbin, adrelid) FROM pg_attrdef WHERE adrelid = 't'::regclass",
    );
    assert!(shown.contains("\"position\"("), "{shown}");
}

#[test]
fn the_column_a_quoted_call_makes_is_named_position() {
    let mut e = Engine::new();
    e.execute("CREATE TABLE c AS SELECT \"position\"('hello', 'll')")
        .unwrap();
    assert_eq!(run(&mut e, "SELECT position FROM c"), "3");
}

#[test]
fn position_with_in_is_the_built_in_whatever_the_path_holds() {
    let mut e = Engine::new();
    for sql in [
        "CREATE TABLE t (a text)",
        "INSERT INTO t VALUES ('hello')",
        "CREATE FUNCTION position(a text, b text) RETURNS SETOF int LANGUAGE sql \
         AS 'SELECT 500 + length(a) * 10 + length(b)'",
        "CREATE FUNCTION f() RETURNS SETOF int LANGUAGE sql \
         AS 'SELECT POSITION(''l'' IN a) FROM t'",
    ] {
        e.execute(sql).unwrap_or_else(|err| panic!("{sql}: {err}"));
    }
    assert_eq!(run(&mut e, "SELECT POSITION('l' IN a) FROM t"), "3");
    assert_eq!(run(&mut e, "SELECT f()"), "3");
    assert_eq!(run(&mut e, "SELECT \"position\"('l', a) FROM t"), "515");
}

/// A policy and a default are printed by code of their own.
#[test]
fn a_policy_and_a_default_keep_the_syntax_of_position() {
    let mut e = Engine::new();
    for sql in [
        "CREATE TABLE t (a text, n int DEFAULT POSITION('.' IN random()::text), \
         m int DEFAULT \"position\"(random()::text, '.'))",
        "ALTER TABLE t ENABLE ROW LEVEL SECURITY",
        "CREATE POLICY p ON t USING (POSITION('l' IN a) = 3) \
         WITH CHECK (\"position\"(a, 'l') = 3)",
    ] {
        e.execute(sql).unwrap_or_else(|err| panic!("{sql}: {err}"));
    }
    let policy = &e.catalog().get("t").unwrap().schema().policies[0];
    for (text, call) in [
        (&policy.using_expr, "POSITION(("),
        (&policy.with_check_expr, "\"position\"("),
    ] {
        let text = text.as_ref().unwrap();
        assert!(text.contains(call), "{text}");
        spg_sql::parser::parse_expression(text).unwrap();
    }
    let default = |c: &str| {
        format!(
            "SELECT pg_get_expr(d.adbin, d.adrelid) FROM pg_attrdef d JOIN pg_attribute a \
             ON a.attrelid = d.adrelid AND a.attnum = d.adnum \
             WHERE d.adrelid = 't'::regclass AND a.attname = '{c}'"
        )
    };
    // as PostgreSQL 18.6 prints them
    for (column, want) in [
        ("n", "POSITION(('.'::text) IN ((random())::text))"),
        ("m", "\"position\"((random())::text, '.'::text)"),
    ] {
        assert_eq!(run(&mut e, &default(column)), want);
    }
}
