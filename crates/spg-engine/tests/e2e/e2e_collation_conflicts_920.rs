//! 9.2.0 — collation derivation as PostgreSQL 18.6 does it. Two different
//! explicit collations meeting anywhere are refused before the statement
//! runs (42P21); two different implicit ones are refused where something
//! is sorted or grouped by them (42P21 with a hint), and where a
//! comparison or a collation-sensitive function meets them on a row
//! (42P22). A query's output column that two implicit collations met in
//! has none, and an outer query sorting or grouping by it is refused.
//!
//! Each statement's expected text is PostgreSQL 18.6's output for it, as
//! psql prints it unaligned: rows `|`-joined with `t` / `f` and NULL empty,
//! an error as `ERROR:  <SQLSTATE>: <message>` with its HINT, a command by
//! its tag.

use spg_engine::{Engine, QueryResult};
use spg_storage::Value;

fn shown(v: &Value<'_>) -> String {
    match v {
        Value::Null => String::new(),
        Value::Bool(b) => String::from(if *b { "t" } else { "f" }),
        other => spg_engine::eval::value_to_text(other),
    }
}

fn run(e: &mut Engine, sql: &str) -> String {
    match e.execute(sql) {
        Ok(QueryResult::Rows { rows, .. }) => rows
            .iter()
            .map(|r| r.values.iter().map(shown).collect::<Vec<_>>().join("|"))
            .collect::<Vec<_>>()
            .join("\n"),
        Ok(_) => String::new(),
        Err(err) => {
            let (code, msg) = spg_engine::sqlstate::error_to_wire(&err);
            let msg = msg.strip_prefix("parse: ").unwrap_or(&msg).to_string();
            format!("ERROR:  {code}: {msg}")
        }
    }
}

fn replay(cases: &[(&str, &str)]) {
    let mut e = Engine::new();
    for (sql, want) in cases {
        let got = run(&mut e, sql);
        let tag = want.starts_with(|c: char| c.is_ascii_uppercase())
            && want
                .chars()
                .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == ' ');
        if tag {
            assert!(!got.starts_with("ERROR"), "{sql}: {got}");
        } else {
            assert_eq!(&got, want, "{sql}");
        }
    }
}

#[test]
fn collations_meet_as_postgres_assigns_them() {
    replay(CASES);
}

#[test]
fn a_query_output_two_collations_met_in_has_none() {
    replay(OUTPUTS);
}

/// The same refusals from a WHERE clause, which the compiled evaluator runs.
#[test]
fn a_filter_meets_them_as_a_projection_does() {
    replay(FILTERS);
}

const CASES: &[(&str, &str)] = &[
    (
        "CREATE TABLE t (a text COLLATE \"C\", b text COLLATE \"POSIX\", c text, v varchar(5) COLLATE \"C\", n int)",
        "CREATE TABLE",
    ),
    ("INSERT INTO t VALUES ('x','y','z','w',1)", "INSERT 0 1"),
    (
        "SELECT 'x' COLLATE \"C\" < 'y' COLLATE \"POSIX\"",
        "ERROR:  42P21: collation mismatch between explicit collations \"C\" and \"POSIX\"",
    ),
    (
        "SELECT 'x' COLLATE \"C\" || 'y' COLLATE \"POSIX\"",
        "ERROR:  42P21: collation mismatch between explicit collations \"C\" and \"POSIX\"",
    ),
    (
        "SELECT lower('x' COLLATE \"C\") < 'y' COLLATE \"POSIX\"",
        "ERROR:  42P21: collation mismatch between explicit collations \"C\" and \"POSIX\"",
    ),
    (
        "SELECT ARRAY['a' COLLATE \"C\", 'b' COLLATE \"POSIX\"]",
        "ERROR:  42P21: collation mismatch between explicit collations \"C\" and \"POSIX\"",
    ),
    (
        "SELECT 'a' COLLATE \"C\" IN ('b' COLLATE \"POSIX\")",
        "ERROR:  42P21: collation mismatch between explicit collations \"C\" and \"POSIX\"",
    ),
    (
        "SELECT CASE WHEN true THEN 'a' COLLATE \"C\" ELSE 'b' COLLATE \"POSIX\" END",
        "ERROR:  42P21: collation mismatch between explicit collations \"C\" and \"POSIX\"",
    ),
    (
        "SELECT 'x' COLLATE \"C\" < 'y' COLLATE \"default\"",
        "ERROR:  42P21: collation mismatch between explicit collations \"C\" and \"default\"",
    ),
    (
        "SELECT a COLLATE \"C\" < b COLLATE \"POSIX\" FROM t",
        "ERROR:  42P21: collation mismatch between explicit collations \"C\" and \"POSIX\"",
    ),
    (
        "SELECT v COLLATE \"POSIX\" < a COLLATE \"C\" FROM t",
        "ERROR:  42P21: collation mismatch between explicit collations \"POSIX\" and \"C\"",
    ),
    (
        "SELECT coalesce('x' COLLATE \"C\", 'y' COLLATE \"POSIX\")",
        "ERROR:  42P21: collation mismatch between explicit collations \"C\" and \"POSIX\"",
    ),
    (
        "SELECT greatest('x' COLLATE \"C\", 'y' COLLATE \"POSIX\")",
        "ERROR:  42P21: collation mismatch between explicit collations \"C\" and \"POSIX\"",
    ),
    (
        "SELECT 'x' COLLATE \"C\" BETWEEN 'a' AND 'z' COLLATE \"POSIX\"",
        "ERROR:  42P21: collation mismatch between explicit collations \"C\" and \"POSIX\"",
    ),
    (
        "SELECT 'x' COLLATE \"C\" LIKE 'y' COLLATE \"POSIX\"",
        "ERROR:  42P21: collation mismatch between explicit collations \"C\" and \"POSIX\"",
    ),
    (
        "SELECT ('x' COLLATE \"C\", 1) = ('y' COLLATE \"POSIX\", 1)",
        "ERROR:  42P21: collation mismatch between explicit collations \"C\" and \"POSIX\"",
    ),
    (
        "SELECT nullif('x' COLLATE \"C\", 'y' COLLATE \"POSIX\")",
        "ERROR:  42P21: collation mismatch between explicit collations \"C\" and \"POSIX\"",
    ),
    (
        "SELECT 'x' COLLATE \"C\" < any(array['y' COLLATE \"POSIX\"])",
        "ERROR:  42P21: collation mismatch between explicit collations \"C\" and \"POSIX\"",
    ),
    (
        "SELECT concat('x' COLLATE \"C\", 'y' COLLATE \"POSIX\")",
        "ERROR:  42P21: collation mismatch between explicit collations \"C\" and \"POSIX\"",
    ),
    (
        "SELECT format('%s', 'x' COLLATE \"C\") < 'y' COLLATE \"POSIX\"",
        "ERROR:  42P21: collation mismatch between explicit collations \"C\" and \"POSIX\"",
    ),
    (
        "SELECT upper('x' COLLATE \"C\") || upper('y' COLLATE \"POSIX\")",
        "ERROR:  42P21: collation mismatch between explicit collations \"C\" and \"POSIX\"",
    ),
    (
        "SELECT 1 WHERE 'x' COLLATE \"C\" < 'y' COLLATE \"POSIX\"",
        "ERROR:  42P21: collation mismatch between explicit collations \"C\" and \"POSIX\"",
    ),
    (
        "SELECT 1 ORDER BY 'x' COLLATE \"C\" || 'y' COLLATE \"POSIX\"",
        "ERROR:  42P21: collation mismatch between explicit collations \"C\" and \"POSIX\"",
    ),
    (
        "SELECT a COLLATE \"C\" FROM t UNION SELECT b COLLATE \"POSIX\" FROM t",
        "ERROR:  42P21: collation mismatch between explicit collations \"C\" and \"POSIX\"",
    ),
    (
        "SELECT (SELECT 'x' COLLATE \"C\" < 'y' COLLATE \"POSIX\")",
        "ERROR:  42P21: collation mismatch between explicit collations \"C\" and \"POSIX\"",
    ),
    (
        "SELECT * FROM t WHERE EXISTS (SELECT 1 WHERE 'x' COLLATE \"C\" = 'y' COLLATE \"POSIX\")",
        "ERROR:  42P21: collation mismatch between explicit collations \"C\" and \"POSIX\"",
    ),
    (
        "EXPLAIN (COSTS OFF) SELECT 'x' COLLATE \"C\" < 'y' COLLATE \"POSIX\"",
        "ERROR:  42P21: collation mismatch between explicit collations \"C\" and \"POSIX\"",
    ),
    (
        "PREPARE p AS SELECT 'x' COLLATE \"C\" < $1 COLLATE \"POSIX\"",
        "ERROR:  42P21: collation mismatch between explicit collations \"C\" and \"POSIX\"",
    ),
    (
        "UPDATE t SET c = 'x' COLLATE \"C\" || 'y' COLLATE \"POSIX\"",
        "ERROR:  42P21: collation mismatch between explicit collations \"C\" and \"POSIX\"",
    ),
    (
        "DELETE FROM t WHERE 'x' COLLATE \"C\" = 'y' COLLATE \"POSIX\"",
        "ERROR:  42P21: collation mismatch between explicit collations \"C\" and \"POSIX\"",
    ),
    (
        "INSERT INTO t (c) VALUES ('x' COLLATE \"C\" || 'y' COLLATE \"POSIX\")",
        "ERROR:  42P21: collation mismatch between explicit collations \"C\" and \"POSIX\"",
    ),
    (
        "CREATE TABLE t2 (a text, CHECK (a COLLATE \"C\" < 'z' COLLATE \"POSIX\"))",
        "ERROR:  42P21: collation mismatch between explicit collations \"C\" and \"POSIX\"",
    ),
    (
        "SELECT length('x' COLLATE \"C\") + length('y' COLLATE \"POSIX\")",
        "2",
    ),
    (
        "SELECT ('x' COLLATE \"C\" = 'y') = ('z' COLLATE \"POSIX\" = 'w')",
        "t",
    ),
    ("SELECT 'x' COLLATE \"C\" < 'y' COLLATE \"C\"", "t"),
    ("SELECT a COLLATE \"C\" < b FROM t", "t"),
    ("SELECT ('x' || 'y' COLLATE \"C\") COLLATE \"POSIX\"", "xy"),
    (
        "SELECT CASE 'x' COLLATE \"C\" WHEN 'y' COLLATE \"POSIX\" THEN 1 END",
        "",
    ),
    (
        "SELECT * FROM t WHERE a COLLATE \"C\" IN (SELECT b COLLATE \"POSIX\" FROM t)",
        "",
    ),
    (
        "SELECT 'x' COLLATE \"nope\" < 'y' COLLATE \"POSIX\"",
        "ERROR:  42704: collation \"nope\" for encoding \"UTF8\" does not exist",
    ),
    (
        "SELECT a < b FROM t",
        "ERROR:  42P22: could not determine which collation to use for string comparison\nHINT:  Use the COLLATE clause to set the collation explicitly.",
    ),
    (
        "SELECT a = b FROM t",
        "ERROR:  42P22: could not determine which collation to use for string comparison\nHINT:  Use the COLLATE clause to set the collation explicitly.",
    ),
    (
        "SELECT a <> b FROM t",
        "ERROR:  42P22: could not determine which collation to use for string comparison\nHINT:  Use the COLLATE clause to set the collation explicitly.",
    ),
    (
        "SELECT * FROM t WHERE a < b",
        "ERROR:  42P22: could not determine which collation to use for string comparison\nHINT:  Use the COLLATE clause to set the collation explicitly.",
    ),
    (
        "SELECT v < b FROM t",
        "ERROR:  42P22: could not determine which collation to use for string comparison\nHINT:  Use the COLLATE clause to set the collation explicitly.",
    ),
    (
        "SELECT a IS DISTINCT FROM b FROM t",
        "ERROR:  42P22: could not determine which collation to use for string comparison\nHINT:  Use the COLLATE clause to set the collation explicitly.",
    ),
    (
        "SELECT a = any(array[b]) FROM t",
        "ERROR:  42P22: could not determine which collation to use for string comparison\nHINT:  Use the COLLATE clause to set the collation explicitly.",
    ),
    (
        "SELECT a || b = 'xy' FROM t",
        "ERROR:  42P22: could not determine which collation to use for string comparison\nHINT:  Use the COLLATE clause to set the collation explicitly.",
    ),
    (
        "SELECT * FROM t WHERE a IN (b, c)",
        "ERROR:  42P22: could not determine which collation to use for string comparison\nHINT:  Use the COLLATE clause to set the collation explicitly.",
    ),
    (
        "SELECT CASE a WHEN b THEN 1 END FROM t",
        "ERROR:  42P22: could not determine which collation to use for string comparison\nHINT:  Use the COLLATE clause to set the collation explicitly.",
    ),
    (
        "SELECT upper(a || b) FROM t",
        "ERROR:  42P22: could not determine which collation to use for upper() function\nHINT:  Use the COLLATE clause to set the collation explicitly.",
    ),
    (
        "SELECT lower(a || b) FROM t",
        "ERROR:  42P22: could not determine which collation to use for lower() function\nHINT:  Use the COLLATE clause to set the collation explicitly.",
    ),
    (
        "SELECT initcap(a || b) FROM t",
        "ERROR:  42P22: could not determine which collation to use for initcap() function\nHINT:  Use the COLLATE clause to set the collation explicitly.",
    ),
    (
        "SELECT (a || b) LIKE 'x%' FROM t",
        "ERROR:  42P22: could not determine which collation to use for LIKE\nHINT:  Use the COLLATE clause to set the collation explicitly.",
    ),
    (
        "SELECT a ILIKE b FROM t",
        "ERROR:  42P22: could not determine which collation to use for ILIKE\nHINT:  Use the COLLATE clause to set the collation explicitly.",
    ),
    (
        "SELECT a ~ b FROM t",
        "ERROR:  42P22: could not determine which collation to use for regular expression\nHINT:  Use the COLLATE clause to set the collation explicitly.",
    ),
    (
        "SELECT greatest(a, b) FROM t",
        "ERROR:  42P22: could not determine which collation to use for string comparison\nHINT:  Use the COLLATE clause to set the collation explicitly.",
    ),
    (
        "SELECT nullif(a, b) FROM t",
        "ERROR:  42P22: could not determine which collation to use for string comparison\nHINT:  Use the COLLATE clause to set the collation explicitly.",
    ),
    (
        "SELECT position(a in b) FROM t",
        "ERROR:  42P22: could not determine which collation to use for string comparison\nHINT:  Use the COLLATE clause to set the collation explicitly.",
    ),
    (
        "SELECT replace(a, b, 'q') FROM t",
        "ERROR:  42P22: could not determine which collation to use for string comparison\nHINT:  Use the COLLATE clause to set the collation explicitly.",
    ),
    (
        "SELECT strpos(a, b) FROM t",
        "ERROR:  42P22: could not determine which collation to use for string comparison\nHINT:  Use the COLLATE clause to set the collation explicitly.",
    ),
    ("SELECT a || b FROM t", "xy"),
    ("SELECT max(a || b) FROM t", "xy"),
    ("SELECT a < b COLLATE \"C\" FROM t", "t"),
    ("SELECT * FROM t WHERE c = a", ""),
    ("SELECT a, b FROM t ORDER BY a, b", "x|y"),
    ("SELECT a || b FROM t GROUP BY a, b", "xy"),
    (
        "SELECT a FROM t UNION ALL SELECT b FROM t ORDER BY 1",
        "ERROR:  42P22: could not determine which collation to use for string comparison\nHINT:  Use the COLLATE clause to set the collation explicitly.",
    ),
    ("SELECT a FROM t UNION SELECT c FROM t ORDER BY 1", "x\nz"),
    (
        "SELECT a FROM t UNION SELECT 'q' COLLATE \"POSIX\" ORDER BY 1",
        "q\nx",
    ),
    ("SELECT a < b FROM t WHERE false", ""),
    (
        "SELECT * FROM t ORDER BY a || b",
        "ERROR:  42P21: collation mismatch between implicit collations \"C\" and \"POSIX\"\nHINT:  You can choose the collation by applying the COLLATE clause to one or both expressions.",
    ),
    (
        "SELECT a || b AS ab FROM t ORDER BY ab",
        "ERROR:  42P21: collation mismatch between implicit collations \"C\" and \"POSIX\"\nHINT:  You can choose the collation by applying the COLLATE clause to one or both expressions.",
    ),
    (
        "SELECT a || b FROM t GROUP BY 1",
        "ERROR:  42P21: collation mismatch between implicit collations \"C\" and \"POSIX\"\nHINT:  You can choose the collation by applying the COLLATE clause to one or both expressions.",
    ),
    (
        "SELECT DISTINCT a || b FROM t",
        "ERROR:  42P21: collation mismatch between implicit collations \"C\" and \"POSIX\"\nHINT:  You can choose the collation by applying the COLLATE clause to one or both expressions.",
    ),
    (
        "SELECT DISTINCT ON (a || b) a FROM t",
        "ERROR:  42P21: collation mismatch between implicit collations \"C\" and \"POSIX\"\nHINT:  You can choose the collation by applying the COLLATE clause to one or both expressions.",
    ),
    (
        "SELECT a FROM t UNION SELECT b FROM t",
        "ERROR:  42P21: collation mismatch between implicit collations \"C\" and \"POSIX\"\nHINT:  You can choose the collation by applying the COLLATE clause to one or both expressions.",
    ),
    (
        "SELECT a, b FROM t UNION SELECT b, a FROM t",
        "ERROR:  42P21: collation mismatch between implicit collations \"C\" and \"POSIX\"\nHINT:  You can choose the collation by applying the COLLATE clause to one or both expressions.",
    ),
    (
        "SELECT a FROM t INTERSECT SELECT b FROM t",
        "ERROR:  42P21: collation mismatch between implicit collations \"C\" and \"POSIX\"\nHINT:  You can choose the collation by applying the COLLATE clause to one or both expressions.",
    ),
    (
        "SELECT a FROM t EXCEPT ALL SELECT b FROM t",
        "ERROR:  42P21: collation mismatch between implicit collations \"C\" and \"POSIX\"\nHINT:  You can choose the collation by applying the COLLATE clause to one or both expressions.",
    ),
    (
        "SELECT count(DISTINCT a || b) FROM t",
        "ERROR:  42P21: collation mismatch between implicit collations \"C\" and \"POSIX\"\nHINT:  You can choose the collation by applying the COLLATE clause to one or both expressions.",
    ),
    (
        "SELECT string_agg(a || b, ',' ORDER BY a || b) FROM t",
        "ERROR:  42P21: collation mismatch between implicit collations \"C\" and \"POSIX\"\nHINT:  You can choose the collation by applying the COLLATE clause to one or both expressions.",
    ),
    (
        "SELECT row_number() OVER (ORDER BY a || b) FROM t",
        "ERROR:  42P21: collation mismatch between implicit collations \"C\" and \"POSIX\"\nHINT:  You can choose the collation by applying the COLLATE clause to one or both expressions.",
    ),
    (
        "SELECT row_number() OVER (PARTITION BY a || b) FROM t",
        "ERROR:  42P21: collation mismatch between implicit collations \"C\" and \"POSIX\"\nHINT:  You can choose the collation by applying the COLLATE clause to one or both expressions.",
    ),
    (
        "SELECT x FROM (SELECT a || b AS x FROM t) s ORDER BY 1",
        "ERROR:  42P22: could not determine which collation to use for string comparison\nHINT:  Use the COLLATE clause to set the collation explicitly.",
    ),
    (
        "CREATE INDEX ON t ((a || b))",
        "ERROR:  42P22: could not determine which collation to use for index expression\nHINT:  Use the COLLATE clause to set the collation explicitly.",
    ),
    ("CREATE INDEX ON t ((a || b) COLLATE \"C\")", "CREATE INDEX"),
    (
        "CREATE VIEW vw AS SELECT a || b AS ab FROM t",
        "ERROR:  42P22: could not determine which collation to use for view column \"ab\"\nHINT:  Use the COLLATE clause to set the collation explicitly.",
    ),
    (
        "CREATE VIEW vw2 AS SELECT (a || b) COLLATE \"C\" AS ab FROM t",
        "CREATE VIEW",
    ),
    ("SELECT * FROM vw2", "xy"),
    (
        "CREATE TABLE t3 (a text COLLATE \"C\", b text COLLATE \"POSIX\", CHECK (a < b))",
        "CREATE TABLE",
    ),
    (
        "INSERT INTO t3 VALUES ('a','b')",
        "ERROR:  42P22: could not determine which collation to use for string comparison\nHINT:  Use the COLLATE clause to set the collation explicitly.",
    ),
    ("CREATE TABLE t4 (n int CHECK (10 / n > 0))", "CREATE TABLE"),
    (
        "INSERT INTO t4 VALUES (0)",
        "ERROR:  22012: division by zero",
    ),
];

const OUTPUTS: &[(&str, &str)] = &[
    (
        "CREATE TABLE t (a text COLLATE \"C\", b text COLLATE \"POSIX\", c text)",
        "CREATE TABLE",
    ),
    (
        "INSERT INTO t VALUES ('x','y','z'), ('p','q','r')",
        "INSERT 0 2",
    ),
    (
        "CREATE TABLE e (a text COLLATE \"C\", b text COLLATE \"POSIX\")",
        "CREATE TABLE",
    ),
    (
        "SELECT x FROM (SELECT a || b AS x FROM t) s ORDER BY 1",
        "ERROR:  42P22: could not determine which collation to use for string comparison\nHINT:  Use the COLLATE clause to set the collation explicitly.",
    ),
    (
        "SELECT x FROM (SELECT a || b AS x FROM e) s ORDER BY 1",
        "ERROR:  42P22: could not determine which collation to use for string comparison\nHINT:  Use the COLLATE clause to set the collation explicitly.",
    ),
    (
        "SELECT x FROM (SELECT a || b AS x FROM t) s GROUP BY x",
        "ERROR:  42P22: could not determine which collation to use for string hashing\nHINT:  Use the COLLATE clause to set the collation explicitly.",
    ),
    (
        "SELECT DISTINCT x FROM (SELECT a || b AS x FROM t) s",
        "ERROR:  42P22: could not determine which collation to use for string hashing\nHINT:  Use the COLLATE clause to set the collation explicitly.",
    ),
    ("SELECT x = 'xy' FROM (SELECT a || b AS x FROM t) s", "t\nf"),
    (
        "SELECT x FROM (SELECT a || b AS x FROM t) s WHERE x < 'z'",
        "xy\npq",
    ),
    (
        "SELECT x || c FROM (SELECT a || b AS x, c FROM t) s ORDER BY 1",
        "pqr\nxyz",
    ),
    (
        "SELECT x FROM (SELECT a || b AS x FROM t) s ORDER BY x COLLATE \"C\"",
        "pq\nxy",
    ),
    (
        "SELECT x FROM (SELECT a AS x FROM t UNION ALL SELECT b FROM t) s ORDER BY 1",
        "ERROR:  42P22: could not determine which collation to use for string comparison\nHINT:  Use the COLLATE clause to set the collation explicitly.",
    ),
    (
        "SELECT x FROM (SELECT a AS x FROM t UNION ALL SELECT b FROM t) s WHERE x = 'x'",
        "x",
    ),
    ("SELECT x < a FROM (SELECT a || b AS x, a FROM t) s", "f\nf"),
    (
        "SELECT a FROM t UNION ALL SELECT b FROM t ORDER BY 1",
        "ERROR:  42P22: could not determine which collation to use for string comparison\nHINT:  Use the COLLATE clause to set the collation explicitly.",
    ),
    (
        "SELECT a FROM e UNION ALL SELECT b FROM e ORDER BY 1",
        "ERROR:  42P22: could not determine which collation to use for string comparison\nHINT:  Use the COLLATE clause to set the collation explicitly.",
    ),
    (
        "SELECT x FROM (SELECT a AS x FROM t) s UNION SELECT b FROM t ORDER BY 1",
        "ERROR:  42P21: collation mismatch between implicit collations \"C\" and \"POSIX\"\nHINT:  You can choose the collation by applying the COLLATE clause to one or both expressions.",
    ),
    (
        "SELECT y FROM (SELECT x AS y FROM (SELECT a || b AS x FROM t) s) s2 ORDER BY 1",
        "ERROR:  42P22: could not determine which collation to use for string comparison\nHINT:  Use the COLLATE clause to set the collation explicitly.",
    ),
    (
        "WITH w AS (SELECT a || b AS x FROM t) SELECT x FROM w ORDER BY 1",
        "ERROR:  42P22: could not determine which collation to use for string comparison\nHINT:  Use the COLLATE clause to set the collation explicitly.",
    ),
    (
        "SELECT x FROM (SELECT a || b AS x FROM t) s ORDER BY x || 'z'",
        "pq\nxy",
    ),
];

const FILTERS: &[(&str, &str)] = &[
    (
        "CREATE TABLE t (a text COLLATE \"C\", b text COLLATE \"POSIX\", c text)",
        "CREATE TABLE",
    ),
    ("INSERT INTO t VALUES ('x','y','z')", "INSERT 0 1"),
    (
        "SELECT count(*) FROM t WHERE a = b",
        "ERROR:  42P22: could not determine which collation to use for string comparison\nHINT:  Use the COLLATE clause to set the collation explicitly.",
    ),
    (
        "SELECT count(*) FROM t WHERE a <> b",
        "ERROR:  42P22: could not determine which collation to use for string comparison\nHINT:  Use the COLLATE clause to set the collation explicitly.",
    ),
    (
        "SELECT count(*) FROM t WHERE upper(a || b) = 'X'",
        "ERROR:  42P22: could not determine which collation to use for upper() function\nHINT:  Use the COLLATE clause to set the collation explicitly.",
    ),
    (
        "SELECT count(*) FROM t WHERE (a || b) LIKE 'x%'",
        "ERROR:  42P22: could not determine which collation to use for LIKE\nHINT:  Use the COLLATE clause to set the collation explicitly.",
    ),
    (
        "SELECT count(*) FROM t WHERE a IN (b, 'q')",
        "ERROR:  42P22: could not determine which collation to use for string comparison\nHINT:  Use the COLLATE clause to set the collation explicitly.",
    ),
    (
        "SELECT count(*) FROM t WHERE a = any(array[b])",
        "ERROR:  42P22: could not determine which collation to use for string comparison\nHINT:  Use the COLLATE clause to set the collation explicitly.",
    ),
    (
        "SELECT count(*) FROM t WHERE nullif(a, b) IS NULL",
        "ERROR:  42P22: could not determine which collation to use for string comparison\nHINT:  Use the COLLATE clause to set the collation explicitly.",
    ),
    (
        "SELECT count(*) FROM t WHERE a ~ b",
        "ERROR:  42P22: could not determine which collation to use for regular expression\nHINT:  Use the COLLATE clause to set the collation explicitly.",
    ),
    (
        "SELECT count(*) FROM t WHERE a IS DISTINCT FROM b",
        "ERROR:  42P22: could not determine which collation to use for string comparison\nHINT:  Use the COLLATE clause to set the collation explicitly.",
    ),
    (
        "SELECT count(*) FROM t WHERE CASE a WHEN b THEN true ELSE false END",
        "ERROR:  42P22: could not determine which collation to use for string comparison\nHINT:  Use the COLLATE clause to set the collation explicitly.",
    ),
    ("SELECT count(*) FROM t WHERE a = c", "0"),
];
