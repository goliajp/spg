//! 9.2.0 — `OPERATOR([schema.]op)` as PostgreSQL 18.6 reads and refuses it:
//! the prefix form runs, an operator no types match is named with the schema
//! it was written with, a missing schema is reported as such, and the caret
//! is at the OPERATOR keyword. SPG named the operator without its schema,
//! put no caret (or one inside the parentheses), called a missing schema a
//! missing operator, and refused the prefix form as a syntax error.

use crate::common;
use crate::e2e_error_position_900::{at, open, refused, run};

#[test]
fn an_explicit_operator_is_read_and_refused_as_postgresql_does() {
    let dir = common::tmp_base().join(format!("spg-e2e-explicit-op-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (raw, addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("spg.db"))
        .with_pgwire()
        .spawn();
    let _child = common::ChildGuard(raw);
    let mut s = open(addrs.pgwire.as_ref().unwrap());
    for sql in [
        "CREATE SCHEMA s",
        "CREATE FUNCTION s.f(int, int) RETURNS int LANGUAGE sql AS 'SELECT $1 + $2'",
        "CREATE FUNCTION s.g(int) RETURNS int LANGUAGE sql AS 'SELECT -$1'",
        "CREATE OPERATOR s.=== (LEFTARG = int, RIGHTARG = int, FUNCTION = s.f)",
        "CREATE OPERATOR s.=== (RIGHTARG = int, FUNCTION = s.g)",
        "SELECT 1 OPERATOR(s.===) 2",
        "SELECT OPERATOR(s.===) 2",
    ] {
        run(&mut s, sql);
    }
    for (sql, code, message) in [
        (
            "SELECT 1 OPERATOR(s.===) 'x'::text",
            "42883",
            "operator does not exist: integer s.=== text",
        ),
        (
            "SELECT 1 + 1, 2 OPERATOR(s.===) 'y'::text",
            "42883",
            "operator does not exist: integer s.=== text",
        ),
        (
            "SELECT 1 OPERATOR(nosch.===) 2",
            "3F000",
            "schema \"nosch\" does not exist",
        ),
    ] {
        let (got_code, msg, pos) = refused(&mut s, sql);
        assert_eq!(
            (got_code.as_str(), msg.as_str(), pos),
            (code, message, Some(at(sql, "OPERATOR"))),
            "{sql}"
        );
    }
}
