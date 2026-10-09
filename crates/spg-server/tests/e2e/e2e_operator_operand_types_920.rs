//! 9.2.0 — `||` and `+` resolved from their operands' types, as
//! PostgreSQL 18.6 resolves them.
//!
//! `'{3}' || ARRAY[1,2]` concatenated text (`{3}{1,2}`) where PostgreSQL
//! reads the literal as an array and answers `{3,1,2}`; typed text beside
//! an integer array was text concatenation where PostgreSQL has no such
//! operator; and `date + '1 day'` was refused with the wrong reason.

use crate::common;
use crate::e2e_error_position_900::{at, open, refused, run};
use crate::e2e_table_locks_920::ok;

#[test]
fn operands_choose_the_operator() {
    let dir = common::tmp_base().join(format!("spg-e2e-op-types-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (raw, addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("spg.db"))
        .with_pgwire()
        .spawn();
    let _child = common::ChildGuard(raw);
    let mut s = open(addrs.pgwire.as_ref().unwrap());
    run(&mut s, "CREATE TABLE ta (a int[], t text)");
    run(&mut s, "INSERT INTO ta VALUES ('{1,2}', 'a')");
    for (sql, want) in [
        ("SELECT '{3}' || ARRAY[1,2]", "{3,1,2}"),
        ("SELECT '{3}' || a FROM ta", "{3,1,2}"),
        ("SELECT ARRAY['x'] || 'y'::text", "{x,y}"),
        ("SELECT (ARRAY[1,2] || NULL)::text", "{1,2}"),
    ] {
        assert_eq!(ok(&mut s, sql), [want], "{sql}");
    }
    for (sql, code, msg, needle) in [
        (
            "SELECT 'a'::text || ARRAY[1,2]",
            "42883",
            "operator does not exist: text || integer[]",
            "||",
        ),
        (
            "SELECT ARRAY[1,2] || 'a'::text",
            "42883",
            "operator does not exist: integer[] || text",
            "||",
        ),
        (
            "SELECT t || a FROM ta",
            "42883",
            "operator does not exist: text || integer[]",
            "||",
        ),
        (
            "SELECT 'a' || ARRAY[1,2]",
            "22P02",
            "malformed array literal: \"a\"",
            "'a'",
        ),
        // a text array reads the literal as an array too
        (
            "SELECT ARRAY['a','b'] || 'c'",
            "22P02",
            "malformed array literal: \"c\"",
            "'c'",
        ),
        (
            "SELECT make_date(2024,1,2) + '1 day'",
            "42725",
            "operator is not unique: date + unknown",
            "+",
        ),
        (
            "SELECT '1 day' + make_date(2024,1,2)",
            "42725",
            "operator is not unique: unknown + date",
            "+",
        ),
    ] {
        let (got_code, got_msg, pos) = refused(&mut s, sql);
        assert_eq!(got_code, code, "{sql}");
        assert!(got_msg.starts_with(msg), "{sql}: {got_msg}");
        assert_eq!(pos, Some(at(sql, needle)), "{sql}");
    }
}
