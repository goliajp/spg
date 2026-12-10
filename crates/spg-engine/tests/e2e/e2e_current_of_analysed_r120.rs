//! `WHERE CURRENT OF c` names a cursor, and the parser reads it as an
//! internal call. Analysing an UPDATE's or DELETE's WHERE for functions that
//! do not exist must not take that call for one: PostgreSQL 18.6 accepts the
//! statement at Parse, in PREPARE and in a SQL function's body, with or
//! without an `UPDATE … FROM`. Expected values are PostgreSQL 18.6's.

use crate::e2e_fk_internal_triggers_920::run;
use spg_engine::Engine;

fn engine() -> Engine {
    let mut e = Engine::new();
    for sql in [
        "CREATE TABLE ct (a int, b text)",
        "INSERT INTO ct VALUES (1, 'a'), (2, 'b')",
        "CREATE TABLE u (a int)",
        "INSERT INTO u VALUES (1)",
    ] {
        assert_eq!(run(&mut e, sql), "", "{sql}");
    }
    e
}

#[test]
fn current_of_is_analysed_at_parse_as_a_cursor() {
    let e = engine();
    // the extended protocol's Parse: the statement prepared, then analysed
    for sql in [
        "UPDATE ct SET b = 'x' WHERE CURRENT OF c",
        "DELETE FROM ct WHERE CURRENT OF c",
        "UPDATE ct SET b = 'x' FROM u WHERE CURRENT OF c",
    ] {
        let stmt = e.prepare(sql).unwrap();
        let described = e.describe_prepared_declared(&stmt, &[]);
        assert!(described.is_ok(), "{sql}: {described:?}");
    }
}

#[test]
fn current_of_runs_from_prepare_and_a_function_body() {
    let mut e = engine();
    for (sql, want) in [
        (
            "CREATE FUNCTION f() RETURNS void LANGUAGE sql AS $$ UPDATE ct SET b = 'z' WHERE CURRENT OF c $$",
            "",
        ),
        ("BEGIN", ""),
        ("DECLARE c CURSOR FOR SELECT * FROM ct FOR UPDATE", ""),
        ("FETCH c", "1|a"),
        ("PREPARE p AS UPDATE ct SET b = 'x' WHERE CURRENT OF c", ""),
        ("EXECUTE p", ""),
        ("SELECT * FROM ct ORDER BY a", "1|x\n2|b"),
        ("SELECT f()", ""),
        ("SELECT * FROM ct ORDER BY a", "1|z\n2|b"),
        ("PREPARE q AS DELETE FROM ct WHERE CURRENT OF c", ""),
        ("EXECUTE q", ""),
        ("SELECT * FROM ct ORDER BY a", "2|b"),
        ("ROLLBACK", ""),
    ] {
        assert_eq!(run(&mut e, sql), want, "{sql}");
    }
}
