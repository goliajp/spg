//! 9.2.0 — a SELECT's constant parts made of immutable operations are
//! computed before any row is read, as PostgreSQL 18.6 plans them, so
//! their errors are raised whether or not a row reaches them: SPG answered
//! `SELECT 1/0 FROM t WHERE false` with no rows, and took the advisory lock
//! of `SELECT pg_advisory_lock(7), 1/0` before failing. What PostgreSQL's
//! simplification drops first is not computed. Expected values are
//! PostgreSQL 18.6's.

use crate::e2e_fk_internal_triggers_920::run;
use spg_engine::Engine;

const DIV: &str = "ERROR:  22012: division by zero";

#[test]
fn a_constant_part_fails_before_any_row_is_read() {
    let mut e = Engine::new();
    for sql in [
        "CREATE TABLE mt (a int, t text)",
        "INSERT INTO mt VALUES (1, 'x'), (2, 'y')",
    ] {
        assert_eq!(run(&mut e, sql), "", "{sql}");
    }
    for (sql, want) in [
        ("SELECT 1/0 FROM mt WHERE false", DIV),
        ("SELECT a FROM mt WHERE 1/0 = 1 AND false", DIV),
        ("SELECT CASE WHEN a > 5 THEN 1/0 ELSE 0 END FROM mt", DIV),
        ("SELECT coalesce(a, 1/0) FROM mt", DIV),
        ("SELECT a FROM mt WHERE a = 1 OR 1/0 = 1", DIV),
        ("SELECT 1/0 FROM mt LIMIT 0", DIV),
        ("SELECT (SELECT 1/0 FROM mt WHERE false)", DIV),
        (
            "SELECT a FROM mt WHERE a > 5 AND sqrt(-1) > 0",
            "ERROR:  2201F: cannot take square root of a negative number",
        ),
        (
            "SELECT 'abc'::int FROM mt WHERE false",
            "ERROR:  22P02: invalid input syntax for type integer: \"abc\"",
        ),
        ("SELECT a FROM mt WHERE a IN (1, 1/0)", DIV),
        ("SELECT a FROM mt WHERE a IN (SELECT 1/0)", DIV),
        ("SELECT a FROM mt ORDER BY 1/0", DIV),
        ("SELECT a FROM mt GROUP BY a HAVING 1/0 = 1", DIV),
        ("SELECT greatest(1, 1/0) FROM mt WHERE false", DIV),
        (
            "SELECT a FROM mt WHERE false UNION ALL SELECT 1/0 FROM mt WHERE false",
            DIV,
        ),
        ("SELECT pg_advisory_lock(7), 1/0", DIV),
        (
            "SELECT count(*) FROM pg_locks WHERE locktype = 'advisory'",
            "0",
        ),
        // what PostgreSQL's simplification drops first is never computed
        ("SELECT a FROM mt WHERE false AND 1/0 = 1", ""),
        ("SELECT a FROM mt WHERE true OR 1/0 = 1 ORDER BY a", "1\n2"),
        ("SELECT CASE WHEN false THEN 1/0 ELSE 0 END", "0"),
        ("SELECT CASE WHEN NULL THEN 1/0 ELSE 0 END", "0"),
        ("SELECT CASE WHEN true THEN 0 ELSE 1/0 END", "0"),
        ("SELECT CASE 1 WHEN 2 THEN 1/0 ELSE 0 END", "0"),
        ("SELECT CASE 1 WHEN 1 THEN 0 ELSE 1/0 END", "0"),
        ("SELECT coalesce(1, 1/0)", "1"),
        // an EXISTS's list is never computed
        (
            "SELECT count(*) FROM mt WHERE a > 5 AND EXISTS (SELECT 1/0 FROM mt m2 WHERE m2.a = mt.a)",
            "0",
        ),
        ("SELECT coalesce(NULL, 1, 1/0)", "1"),
        ("SELECT CASE WHEN 1 = 2 THEN 1/0 ELSE 0 END", "0"),
        ("SELECT a FROM mt WHERE a = 1 AND (false AND 1/0 = 1)", ""),
    ] {
        assert_eq!(run(&mut e, sql), want, "{sql}");
    }
}
