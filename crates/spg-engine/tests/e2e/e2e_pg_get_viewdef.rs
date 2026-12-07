//! v7.37.17 (17.6 siblings) — pg_get_viewdef upgraded from NULL
//! stub to real catalog lookup.

use spg_engine::{Engine, QueryResult};

fn first(e: &mut Engine, sql: &str) -> spg_storage::Value<'static> {
    let r = e
        .execute(sql)
        .unwrap_or_else(|err| panic!("{sql}: {err:?}"));
    let QueryResult::Rows { rows, .. } = r else {
        panic!("expected Rows");
    };
    rows[0].values[0].clone()
}

fn text(v: &spg_storage::Value<'_>) -> String {
    match v {
        spg_storage::Value::Text(s) => s.to_string(),
        other => panic!("expected Text, got {other:?}"),
    }
}

#[test]
fn viewdef_returns_body() {
    let mut e = Engine::new();
    e.execute("CREATE TABLE t (id INT, name TEXT)").unwrap();
    e.execute("CREATE VIEW v_names AS SELECT name FROM t WHERE id > 0")
        .unwrap();
    let def = text(&first(&mut e, "SELECT pg_get_viewdef('v_names')"));
    assert!(
        def.to_lowercase().contains("select") && def.contains("name"),
        "viewdef: {def}"
    );
    // 'public.' qualification accepted.
    let def2 = text(&first(&mut e, "SELECT pg_get_viewdef('public.v_names')"));
    assert_eq!(def, def2);
    // v7.39 (read01 ruleutils.c) — the pretty flag drops the redundant
    // top-level WHERE parentheses, as PG does.
    let def3 = text(&first(&mut e, "SELECT pg_get_viewdef('v_names', true)"));
    assert_eq!(def3, def.replace("WHERE (id > 0)", "WHERE id > 0"));
}

#[test]
fn viewdef_unknown_view_is_refused_and_null_is_null() {
    let mut e = Engine::new();
    // PostgreSQL 18.6: `relation "no_such_view" does not exist` (42P01)
    let err = e
        .execute("SELECT pg_get_viewdef('no_such_view')")
        .expect_err("no such relation");
    assert!(
        format!("{err}").contains("relation \"no_such_view\" does not exist"),
        "{err}"
    );
    assert!(matches!(
        first(&mut e, "SELECT pg_get_viewdef(NULL::text)"),
        spg_storage::Value::Null
    ));
}

#[test]
fn sampled_view_keeps_the_clause_projection_and_filter() {
    let mut e = Engine::new();
    for sql in [
        "CREATE TABLE t (id int, note text)",
        "INSERT INTO t VALUES (1, 'one'), (2, 'two'), (3, 'three')",
        "CREATE VIEW picked AS SELECT s.id AS chosen FROM t s \
         TABLESAMPLE BERNOULLI (100) REPEATABLE (1) WHERE s.id > 1",
        "CREATE VIEW none AS SELECT id FROM t TABLESAMPLE SYSTEM (0)",
        "CREATE VIEW all_rows AS SELECT id FROM t TABLESAMPLE BERNOULLI (100)",
    ] {
        e.execute(sql).unwrap_or_else(|err| panic!("{sql}: {err}"));
    }
    let stored = &e.catalog().view("picked").unwrap().body;
    assert!(
        stored.contains("TABLESAMPLE bernoulli (100) REPEATABLE (1) WHERE"),
        "{stored}"
    );
    assert!(!stored.contains("__tsm_fract"), "{stored}");
    let expected = " SELECT id AS chosen\n   FROM t s TABLESAMPLE bernoulli (100) REPEATABLE (1)\n  WHERE (id > 1);";
    assert_eq!(
        text(&first(&mut e, "SELECT pg_get_viewdef('picked'::regclass)")),
        expected
    );
    assert_eq!(
        text(&first(
            &mut e,
            "SELECT definition FROM pg_views WHERE viewname = 'picked'"
        )),
        expected
    );
    assert_eq!(
        text(&first(
            &mut e,
            "SELECT pg_get_viewdef('picked'::regclass, true)"
        )),
        expected.replace("(id > 1)", "id > 1")
    );
    for (name, clause, n) in [
        ("none", "system (0)", 0),
        ("all_rows", "bernoulli (100)", 3),
    ] {
        assert_eq!(
            text(&first(
                &mut e,
                &format!("SELECT pg_get_viewdef('{name}'::regclass)")
            )),
            format!(" SELECT id\n   FROM t TABLESAMPLE {clause};")
        );
        assert_eq!(
            first(&mut e, &format!("SELECT count(*) FROM {name}")),
            spg_storage::Value::BigInt(n)
        );
    }
    e.execute(&format!("CREATE VIEW restored AS {expected}"))
        .unwrap();
    assert_eq!(
        first(
            &mut e,
            "SELECT array_agg(chosen ORDER BY chosen)::text FROM restored"
        ),
        first(
            &mut e,
            "SELECT array_agg(chosen ORDER BY chosen)::text FROM picked"
        )
    );
    assert_eq!(
        text(&first(
            &mut e,
            "SELECT array_agg(chosen ORDER BY chosen)::text FROM picked"
        )),
        "{2,3}"
    );
}

#[test]
fn written_predicates_are_not_deparsed_as_a_table_sample() {
    let mut e = Engine::new();
    for sql in [
        "CREATE TABLE t (id int)",
        "INSERT INTO t VALUES (1)",
        "CREATE VIEW explicit_draw AS SELECT id FROM t WHERE __tsm_fract(1) < 0 / 100.0",
        "CREATE VIEW explicit_random AS SELECT id FROM t WHERE random() < 0 / 100.0",
    ] {
        e.execute(sql).unwrap_or_else(|err| panic!("{sql}: {err}"));
    }
    for (view, call) in [
        ("explicit_draw", "__tsm_fract(1)"),
        ("explicit_random", "random()"),
    ] {
        let definition = text(&first(
            &mut e,
            &format!("SELECT pg_get_viewdef('{view}'::regclass)"),
        ));
        assert!(
            definition.contains(&format!("WHERE ({call} <")),
            "{definition}"
        );
        assert!(!definition.contains("TABLESAMPLE"), "{definition}");
        assert_eq!(
            first(&mut e, &format!("SELECT count(*) FROM {view}")),
            spg_storage::Value::BigInt(0)
        );
    }
}
