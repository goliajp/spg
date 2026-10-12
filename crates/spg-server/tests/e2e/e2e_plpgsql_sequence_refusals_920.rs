//! 9.2.0 — `nextval`, `currval` and `setval` in a PL/pgSQL body fail as
//! PostgreSQL 18.6 fails them: 42P01 for a sequence that does not exist,
//! 25006 for a write in a read-only transaction, 42501 for one the role
//! may not use. SPG answered 42883 `nextval() requires a sequence resolver
//! (read-only context)` for all three.

use crate::e2e_drop_column_920::start;
use crate::e2e_error_position_900::{field, query};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn a_sequence_call_fails_as_pg_fails_it() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE SEQUENCE s",
        "CREATE ROLE ru LOGIN",
        "GRANT USAGE ON SCHEMA public TO ru",
        "CREATE FUNCTION fn() RETURNS bigint LANGUAGE plpgsql AS $$ \
         BEGIN RETURN nextval('nosuch'); END $$",
    ] {
        ok(&mut s, sql);
    }
    let missing = "relation \"nosuch\" does not exist";
    let check = |s: &mut std::net::TcpStream, sql: &str, code: &str, msg: &str| {
        let msgs = query(s, sql);
        let e = msgs.iter().find(|m| m.ty == b'E').expect(sql);
        assert_eq!(field(&e.body, b'C').as_deref(), Some(code), "{sql}");
        assert_eq!(field(&e.body, b'M').as_deref(), Some(msg), "{sql}");
    };
    for sql in [
        "DO $$ DECLARE v int; BEGIN v := nextval('nosuch'); END $$",
        "DO $$ DECLARE v int; BEGIN v := currval('nosuch'); END $$",
        "DO $$ DECLARE v int; BEGIN v := setval('nosuch', 5); END $$",
        "DO $$ BEGIN IF nextval('nosuch') = 1 THEN END IF; END $$",
        "SELECT fn()",
    ] {
        check(&mut s, sql, "42P01", missing);
    }
    ok(&mut s, "BEGIN READ ONLY");
    check(
        &mut s,
        "DO $$ DECLARE v int; BEGIN v := nextval('s'); END $$",
        "25006",
        "cannot execute nextval() in a read-only transaction",
    );
    ok(&mut s, "ROLLBACK");
    ok(&mut s, "SET ROLE ru");
    check(
        &mut s,
        "DO $$ DECLARE v int; BEGIN v := nextval('s'); END $$",
        "42501",
        "permission denied for sequence s",
    );
    ok(&mut s, "RESET ROLE");
    child.kill().unwrap();
    child.wait().unwrap();
}
