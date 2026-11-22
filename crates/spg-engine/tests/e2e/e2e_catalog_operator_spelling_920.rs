//! 9.2.0 — `OPERATOR(pg_catalog.op)` names the built-in operator only, so
//! over an operand of hstore's or pgvector's type PostgreSQL 18.6 answers
//! 42883 `operator does not exist: hstore pg_catalog.-> unknown`; SPG used
//! the extension's operator. Over built-in operands the spelling is the
//! built-in, typed and shown as it (`(j -> 'a'::text)`), and `||` reads an
//! extension's value as text beside a text operand. SPG takes these types
//! without CREATE EXTENSION, which is how this test uses them. Expected
//! values are PostgreSQL's (with both extensions installed).

use crate::e2e_fk_internal_triggers_920::run;
use spg_engine::Engine;

const HINT: &str = "HINT:  No operator matches the given name and argument types. You might need to add explicit type casts.";

#[test]
fn a_catalog_operator_is_the_built_in_only() {
    let mut e = Engine::new();
    run(
        &mut e,
        "CREATE TABLE hv (id int, h hstore, v vector(2), j jsonb, t text)",
    );
    run(
        &mut e,
        "INSERT INTO hv VALUES (1, 'a=>1', '[1,2]', '{\"a\":1}', 'x')",
    );
    let missing = |d: &str| format!("ERROR:  42883: operator does not exist: {d}\n{HINT}");
    for (sql, want) in [
        (
            "SELECT h OPERATOR(pg_catalog.->) 'a' FROM hv",
            missing("hstore pg_catalog.-> unknown"),
        ),
        (
            "SELECT v OPERATOR(pg_catalog.<->) '[2,3]' FROM hv",
            missing("vector pg_catalog.<-> unknown"),
        ),
        (
            "SELECT 'a=>1'::hstore OPERATOR(pg_catalog.->) 'a'",
            missing("hstore pg_catalog.-> unknown"),
        ),
        (
            "SELECT '[1,2]'::vector OPERATOR(pg_catalog.+) '[2,3]'",
            missing("vector pg_catalog.+ unknown"),
        ),
        (
            "SELECT h OPERATOR(pg_catalog.||) h FROM hv",
            missing("hstore pg_catalog.|| hstore"),
        ),
        (
            "SELECT j OPERATOR(pg_catalog.->) 'a', j OPERATOR(pg_catalog.->>) 'a' FROM hv",
            String::from("1|1"),
        ),
        (
            "SELECT id OPERATOR(pg_catalog.+) 1 OPERATOR(pg_catalog.*) 2 FROM hv",
            String::from("4"),
        ),
        ("SELECT 2 OPERATOR(pg_catalog.*) 3 + 4", String::from("14")),
        (
            "SELECT id FROM hv WHERE id OPERATOR(pg_catalog.=) ANY (ARRAY[1, 2])",
            String::from("1"),
        ),
        (
            "SELECT t OPERATOR(pg_catalog.||) h FROM hv",
            String::from("x\"a\"=>\"1\""),
        ),
        (
            "SELECT h OPERATOR(pg_catalog.||) t FROM hv",
            String::from("\"a\"=>\"1\"x"),
        ),
        (
            "SELECT pg_typeof(id OPERATOR(pg_catalog.+) 1), pg_typeof(j OPERATOR(pg_catalog.->) 'a') FROM hv",
            String::from("integer|jsonb"),
        ),
    ] {
        assert_eq!(run(&mut e, sql), want, "{sql}");
    }
    run(
        &mut e,
        "CREATE VIEW vv AS SELECT id OPERATOR(pg_catalog.+) 1 AS a, j OPERATOR(pg_catalog.->) 'a' AS b FROM hv",
    );
    assert_eq!(
        run(&mut e, "SELECT pg_get_viewdef('vv')"),
        " SELECT (id + 1) AS a,\n    (j -> 'a'::text) AS b\n   FROM hv;"
    );
    assert_eq!(run(&mut e, "SELECT * FROM vv"), "2|1");
    run(
        &mut e,
        "CREATE TABLE ck (n int CHECK (n OPERATOR(pg_catalog.>) 0), d int DEFAULT (1 OPERATOR(pg_catalog.+) 2))",
    );
    assert_eq!(
        run(
            &mut e,
            "SELECT pg_get_constraintdef(oid) FROM pg_constraint WHERE conrelid = 'ck'::regclass"
        ),
        "CHECK ((n > 0))"
    );
    run(
        &mut e,
        "CREATE TABLE gc (a int, c int GENERATED ALWAYS AS (a OPERATOR(pg_catalog.*) 2) STORED)",
    );
    run(&mut e, "INSERT INTO ck (n) VALUES (5)");
    // an index key is computed with no catalog at hand
    run(
        &mut e,
        "CREATE INDEX gci ON gc ((a OPERATOR(pg_catalog.+) 1)) WHERE a OPERATOR(pg_catalog.>) 0",
    );
    run(&mut e, "INSERT INTO gc (a) VALUES (5)");
    assert_eq!(run(&mut e, "SELECT d FROM ck"), "3");
    assert_eq!(run(&mut e, "SELECT a, c FROM gc"), "5|10");
}
