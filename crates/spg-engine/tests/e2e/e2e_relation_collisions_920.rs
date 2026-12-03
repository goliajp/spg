//! 9.2.0 — `CREATE TABLE … AS` and `CREATE MATERIALIZED VIEW` over a name
//! any relation has are PostgreSQL 18.6's 42P07 `relation "x" already
//! exists`, and with IF NOT EXISTS its skipping notice; SPG answered 42000
//! `materialized view "x" already exists` or `would shadow an existing
//! view` (and CREATE VIEW over a table or sequence `would shadow …`), and skipped without a notice. Expected values are PostgreSQL 18.6's.

use crate::e2e_fk_internal_triggers_920::run;
use spg_engine::Engine;

#[test]
fn a_relation_made_from_a_query_collides_as_on_postgresql() {
    let mut e = Engine::new();
    for sql in [
        "CREATE TABLE ca (a int)",
        "CREATE VIEW cv AS SELECT 1",
        "CREATE SEQUENCE cs",
        "CREATE MATERIALIZED VIEW cm AS SELECT 1",
        "CREATE TEMP TABLE tc AS SELECT 1",
    ] {
        assert_eq!(run(&mut e, sql), "", "{sql}");
    }
    for name in ["ca", "cv", "cs", "cm"] {
        let want = format!("ERROR:  42P07: relation \"{name}\" already exists");
        for sql in [
            format!("CREATE TABLE {name} AS SELECT 1"),
            format!("CREATE MATERIALIZED VIEW {name} AS SELECT 1"),
            format!("CREATE VIEW {name} AS SELECT 1"),
        ] {
            assert_eq!(run(&mut e, &sql), want, "{sql}");
        }
    }
    assert_eq!(
        run(&mut e, "CREATE TEMP TABLE tc AS SELECT 1"),
        "ERROR:  42P07: relation \"tc\" already exists"
    );
    for (sql, name) in [
        ("CREATE TABLE IF NOT EXISTS ca AS SELECT 1", "ca"),
        ("CREATE TABLE IF NOT EXISTS cv AS SELECT 1", "cv"),
        (
            "CREATE MATERIALIZED VIEW IF NOT EXISTS cm AS SELECT 1",
            "cm",
        ),
        ("CREATE TEMP TABLE IF NOT EXISTS tc AS SELECT 1", "tc"),
    ] {
        let _ = e.take_notices();
        assert_eq!(run(&mut e, sql), "", "{sql}");
        let notices: Vec<String> = e.take_notices().into_iter().map(|n| n.message).collect();
        assert_eq!(
            notices,
            vec![format!("relation \"{name}\" already exists, skipping")],
            "{sql}"
        );
    }
}
