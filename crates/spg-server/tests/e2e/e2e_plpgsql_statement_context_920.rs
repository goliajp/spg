//! 9.2.0 — an error inside a PL/pgSQL statement's SQL or assignment starts
//! its CONTEXT with what the statement ran, as on PostgreSQL 18.6: `SQL
//! statement "SELECT 1/0"` (a PERFORM's as the SELECT it is, a SELECT
//! INTO's without its INTO, an EXECUTE's string) or `PL/pgSQL assignment
//! "x := 1/0"`, and a PERFORM's own line names PERFORM. A handler's
//! PG_EXCEPTION_CONTEXT reads the same; an error of analysing the statement
//! (a relation that does not exist) has none. SPG gave the function line
//! alone.

use crate::e2e_copy_903::{ok, run};
use crate::e2e_drop_column_920::start;
use crate::e2e_error_position_900::{field, query};
use crate::e2e_table_locks_920::unique_dir;

#[test]
fn a_statements_error_says_what_it_ran() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    ok(&mut s, "CREATE TABLE t (a int PRIMARY KEY)");
    let at = |line: u32, kind: &str| {
        format!("PL/pgSQL function inline_code_block line {line} at {kind}")
    };
    for (sql, first, line, kind) in [
        (
            "DO $$ BEGIN PERFORM 1/0; END $$",
            "SQL statement \"SELECT 1/0\"",
            1,
            "PERFORM",
        ),
        (
            "DO $$ BEGIN INSERT INTO t VALUES (1), (1); END $$",
            "SQL statement \"INSERT INTO t VALUES (1), (1)\"",
            1,
            "SQL statement",
        ),
        (
            "DO $$ BEGIN EXECUTE 'SELECT 1/0'; END $$",
            "SQL statement \"SELECT 1/0\"",
            1,
            "EXECUTE",
        ),
        (
            "DO $$ DECLARE x int; BEGIN x := 1/0; END $$",
            "PL/pgSQL assignment \"x := 1/0\"",
            1,
            "assignment",
        ),
        (
            "DO $$ DECLARE x int; BEGIN SELECT 1/0 INTO x; END $$",
            "SQL statement \"SELECT 1/0\"",
            1,
            "SQL statement",
        ),
        (
            "DO $$\nBEGIN\n  PERFORM 1/0;\nEND $$",
            "SQL statement \"SELECT 1/0\"",
            3,
            "PERFORM",
        ),
    ] {
        let msgs = query(&mut s, sql);
        let e = msgs.iter().find(|m| m.ty == b'E').expect(sql);
        let want = format!("{first}\n{}", at(line, kind));
        assert_eq!(
            field(&e.body, b'W').as_deref(),
            Some(want.as_str()),
            "{sql}"
        );
    }
    // an error of analysing the statement is quoted as QUERY instead
    let msgs = query(&mut s, "DO $$ BEGIN INSERT INTO nosuch VALUES (1); END $$");
    let e = msgs.iter().find(|m| m.ty == b'E').unwrap();
    assert_eq!(
        field(&e.body, b'W').as_deref(),
        Some(at(1, "SQL statement").as_str())
    );
    let r = run(
        &mut s,
        "DO $$ DECLARE c text; BEGIN PERFORM 1/0; EXCEPTION WHEN others THEN \
         GET STACKED DIAGNOSTICS c = PG_EXCEPTION_CONTEXT; RAISE NOTICE '[%]', c; END $$",
        "",
    );
    assert_eq!(
        r.notices,
        [format!(
            "[SQL statement \"SELECT 1/0\"\n{}]",
            at(1, "PERFORM")
        )]
    );
    child.kill().unwrap();
    child.wait().unwrap();
}
