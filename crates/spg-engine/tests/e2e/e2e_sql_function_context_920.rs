//! 9.2.0 — a SQL function's failure carried no CONTEXT and no QUERY.
//! PostgreSQL 18.6 names the function and how far it got: "during
//! inlining" for one it tries to inline (one statement, not a set, no SET
//! clause, not SECURITY DEFINER) while analysing its body or folding it for
//! no arguments, "statement N" otherwise, and places a failure its
//! analysis finds in the body's text. Expected texts are PostgreSQL's.

use crate::e2e_fk_internal_triggers_920::run;
use spg_engine::Engine;

#[test]
fn a_sql_functions_failure_says_where() {
    let mut e = Engine::new();
    for sql in [
        "CREATE TABLE gd (x int)",
        "INSERT INTO gd VALUES (0)",
        "CREATE FUNCTION f1() RETURNS int LANGUAGE sql AS 'SELECT x FROM gd'",
        "CREATE FUNCTION f2() RETURNS int LANGUAGE sql AS 'SELECT 1; SELECT x FROM gd'",
        "CREATE FUNCTION f3() RETURNS int LANGUAGE sql SET work_mem = '64kB' AS 'SELECT x FROM gd'",
        "CREATE FUNCTION f4() RETURNS SETOF int LANGUAGE sql AS 'SELECT x FROM gd'",
        "CREATE FUNCTION f6() RETURNS int LANGUAGE sql SECURITY DEFINER AS 'SELECT x FROM gd'",
        "CREATE FUNCTION f7() RETURNS int LANGUAGE sql AS 'SELECT 1 / 0'",
        "CREATE FUNCTION f9(a int) RETURNS int LANGUAGE sql AS 'SELECT 1 / x FROM gd WHERE x = a'",
        "CREATE FUNCTION f5(a int) RETURNS int LANGUAGE sql AS 'SELECT 1 / a'",
        "CREATE FUNCTION g1() RETURNS int LANGUAGE sql AS 'SELECT f9(x) FROM gd'",
        "CREATE FUNCTION opf(a int, b int) RETURNS int LANGUAGE sql AS 'SELECT a / b'",
        "CREATE OPERATOR /! (FUNCTION = opf, LEFTARG = int, RIGHTARG = int)",
    ] {
        e.execute(sql).unwrap();
    }
    for (sql, want) in [
        ("SELECT f7()", "SQL function \"f7\" during inlining"),
        // constants, folded with the inlined body while planning
        ("SELECT f5(0)", "SQL function \"f5\" during inlining"),
        ("SELECT f5(-1 + 1)", "SQL function \"f5\" during inlining"),
        ("SELECT f5(abs(0))", "SQL function \"f5\" during inlining"),
        ("SELECT 1 /! 0", "SQL function \"opf\" during inlining"),
        ("SELECT f9(0)", "SQL function \"f9\" statement 1"),
        (
            "SELECT g1()",
            "SQL function \"f9\" statement 1\nSQL function \"g1\" statement 1",
        ),
    ] {
        let got = run(&mut e, sql);
        assert!(got.ends_with(&format!("CONTEXT:  {want}")), "{sql}: {got}");
    }
    // over a column the inlined body names no function
    assert_eq!(
        run(&mut e, "SELECT f5(x) FROM gd"),
        "ERROR:  22012: division by zero"
    );
    assert_eq!(
        run(&mut e, "SELECT abs(1), 1 /! x FROM gd"),
        "ERROR:  22012: division by zero"
    );
    e.execute("DROP TABLE gd CASCADE").unwrap();
    // the body quoted as the QUERY, with the failure's place in it
    for (sql, body, at, context) in [
        (
            "SELECT f1()",
            "SELECT x FROM gd",
            15,
            "\"f1\" during inlining",
        ),
        (
            "SELECT f2()",
            "SELECT 1; SELECT x FROM gd",
            25,
            "\"f2\" statement 2",
        ),
        ("SELECT f3()", "SELECT x FROM gd", 15, "\"f3\" statement 1"),
        (
            "SELECT * FROM f4()",
            "SELECT x FROM gd",
            15,
            "\"f4\" statement 1",
        ),
        ("SELECT f6()", "SELECT x FROM gd", 15, "\"f6\" statement 1"),
    ] {
        let got = run(&mut e, sql);
        let want = format!(
            "ERROR:  42P01: relation \"gd\" does not exist\nQUERY:  {at}\u{1f}{body}\n\
             CONTEXT:  SQL function {context}"
        );
        assert_eq!(got, want, "{sql}");
    }
}
