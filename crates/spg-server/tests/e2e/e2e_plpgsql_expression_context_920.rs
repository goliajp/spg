//! 9.2.0 — an error in a PL/pgSQL statement's expression starts its
//! CONTEXT with `PL/pgSQL expression "…"` (or `PL/pgSQL assignment "…"`)
//! only when PostgreSQL 18.6 raises it while planning: a part that reads
//! no variable is folded to a constant then. One that fails only when it
//! runs (`1/x` with x = 0) has the function line alone, and a loop over a
//! query quotes the query as an SQL statement.

use crate::e2e_copy_903::run;
use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::unique_dir;

#[test]
fn the_expression_is_quoted_when_planning_fails() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    let at = |kind: &str| format!("PL/pgSQL function inline_code_block line 1 at {kind}");
    let quoted = |e: &str, kind: &str| format!("PL/pgSQL expression \"{e}\"\n{}", at(kind));
    for (body, context) in [
        (
            "BEGIN IF 1/0 = 1 THEN NULL; END IF;",
            quoted("1/0 = 1", "IF"),
        ),
        (
            "BEGIN CASE 1/0 WHEN 1 THEN NULL; ELSE NULL; END CASE;",
            quoted("1/0", "CASE"),
        ),
        ("BEGIN RAISE NOTICE '%', 1/0;", quoted("1/0", "RAISE")),
        ("BEGIN ASSERT 1/0 = 1;", quoted("1/0 = 1", "ASSERT")),
        (
            "BEGIN FOR i IN 1..1/0 LOOP END LOOP;",
            quoted("1/0", "FOR with integer loop variable"),
        ),
        (
            "DECLARE x int := 0; BEGIN IF x + 1/0 = 1 THEN NULL; END IF;",
            quoted("x + 1/0 = 1", "IF"),
        ),
        (
            "DECLARE x int := 0; BEGIN IF 1/x = 1 THEN NULL; END IF;",
            at("IF"),
        ),
        (
            "DECLARE i int := 0; BEGIN WHILE 1/i = 1 LOOP END LOOP;",
            at("WHILE"),
        ),
        (
            "DECLARE x int := 0; BEGIN RAISE NOTICE '%', 1/x;",
            at("RAISE"),
        ),
        (
            "DECLARE y int; x int := 0; BEGIN y := 1/x;",
            at("assignment"),
        ),
        (
            "DECLARE y int; BEGIN y := 1/0;",
            format!("PL/pgSQL assignment \"y := 1/0\"\n{}", at("assignment")),
        ),
        (
            "DECLARE r record; BEGIN FOR r IN SELECT 1/0 LOOP END LOOP;",
            format!(
                "SQL statement \"SELECT 1/0\"\n{}",
                at("FOR over SELECT rows")
            ),
        ),
        // a literal that does not read as its type fails at parse, which PG
        // reports as a QUERY rather than a quoted expression
        ("BEGIN IF 'abc'::int = 1 THEN NULL; END IF;", at("IF")),
        ("DECLARE x int; BEGIN x := 'abc';", at("assignment")),
    ] {
        let sql = format!("DO $$ {body} END $$");
        let r = run(&mut s, &sql, "");
        assert!(r.error.is_some(), "{sql}");
        assert_eq!(r.context.as_deref(), Some(context.as_str()), "{sql}");
    }
    child.kill().unwrap();
    child.wait().unwrap();
}
