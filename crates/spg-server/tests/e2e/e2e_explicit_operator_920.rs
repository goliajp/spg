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

/// The first column of the first `DataRow`, as text.
fn value(s: &mut std::net::TcpStream, sql: &str) -> String {
    let msgs = crate::e2e_error_position_900::query(s, sql);
    assert!(!msgs.iter().any(|m| m.ty == b'E'), "{sql}: refused");
    let d = msgs.iter().find(|m| m.ty == b'D').expect("a DataRow");
    let len = i32::from_be_bytes([d.body[2], d.body[3], d.body[4], d.body[5]]) as usize;
    String::from_utf8_lossy(&d.body[6..6 + len]).into_owned()
}

/// PostgreSQL binds every `OPERATOR(...)`, built-in or not, at the generic
/// operator rung: below `+` and `*`, above the comparisons. SPG bound a
/// built-in at its bare spelling's rung, so `2 OPERATOR(pg_catalog.*) 3 + 4`
/// answered 10, and refused the prefix form of every built-in.
#[test]
fn an_explicit_builtin_operator_binds_as_postgresql_binds_it() {
    let dir = common::tmp_base().join(format!("spg-e2e-explicit-rung-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let (raw, addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("spg.db"))
        .with_pgwire()
        .spawn();
    let _child = common::ChildGuard(raw);
    let mut s = open(addrs.pgwire.as_ref().unwrap());
    for (sql, want) in [
        ("SELECT 2 OPERATOR(pg_catalog.*) 3 + 4", "14"),
        ("SELECT 10 OPERATOR(pg_catalog.-) 3 - 2", "9"),
        ("SELECT 2 + 3 OPERATOR(pg_catalog.*) 4", "20"),
        ("SELECT 2 OPERATOR(pg_catalog.^) 3 * 2", "64"),
        ("SELECT 'ab' OPERATOR(pg_catalog.~) 'a' || 'b'", "trueb"),
        ("SELECT OPERATOR(pg_catalog.-) 2 + 3", "-5"),
        ("SELECT OPERATOR(pg_catalog.@) -3 + 1", "2"),
        ("SELECT OPERATOR(pg_catalog.|/) 9 + 7", "4"),
        (
            "SELECT 1 OPERATOR(pg_catalog.+) OPERATOR(pg_catalog.-) 2 * 3",
            "-5",
        ),
    ] {
        assert_eq!(value(&mut s, sql), want, "{sql}");
    }
    let sql = "SELECT OPERATOR(pg_catalog.*) 2";
    let (code, msg, pos) = refused(&mut s, sql);
    assert_eq!(
        (code.as_str(), msg.as_str(), pos),
        (
            "42883",
            "operator does not exist: pg_catalog.* integer",
            Some(at(sql, "OPERATOR"))
        ),
    );
}

#[test]
fn an_explicit_catalog_operator_names_its_schema_in_errors() {
    use crate::e2e_error_position_900::{field, read_until_ready, send_msg};

    let dir = crate::e2e_table_locks_920::unique_dir();
    let (child, addr) = crate::e2e_table_locks_920::spawn(&dir);
    let _guard = common::ChildGuard(child);
    let mut s = open(&addr);

    for (sql, signature) in [
        (
            "SELECT 'a'::text OPERATOR(pg_catalog.+) 1",
            "text pg_catalog.+ integer",
        ),
        (
            "SELECT true OPERATOR(pg_catalog.-) false",
            "boolean pg_catalog.- boolean",
        ),
        (
            "SELECT OPERATOR(\"pg_catalog\".-) 'a'::text",
            "pg_catalog.- text",
        ),
        (
            "SELECT 1 OPERATOR(pg_catalog.===) 2",
            "integer pg_catalog.=== integer",
        ),
    ] {
        let (code, message, pos) = refused(&mut s, sql);
        assert_eq!(code, "42883", "{sql}");
        let expected = format!("operator does not exist: {signature}");
        assert_eq!(message, expected, "{sql}");
        assert_eq!(pos, Some(at(sql, "OPERATOR")), "{sql}");

        let mut parse = vec![0];
        parse.extend_from_slice(sql.as_bytes());
        parse.extend_from_slice(&[0, 0, 0]);
        send_msg(&mut s, b'P', &parse);
        send_msg(&mut s, b'B', &[0; 8]);
        send_msg(&mut s, b'E', &[0; 5]);
        send_msg(&mut s, b'S', &[]);
        let replies = read_until_ready(&mut s);
        let error = replies.iter().find(|m| m.ty == b'E').expect(sql);
        assert_eq!(field(&error.body, b'C').as_deref(), Some("42883"), "{sql}");
        assert_eq!(field(&error.body, b'M'), Some(expected), "{sql}");
    }
}

#[test]
fn prefix_operator_results_use_the_overloads_declared_type_on_the_wire() {
    use crate::e2e_error_position_900::{query, read_until_ready, send_msg};
    use crate::e2e_table_locks_920::{spawn, unique_dir};

    let dir = unique_dir();
    let (child, addr) = spawn(&dir);
    let _guard = common::ChildGuard(child);
    let mut s = open(&addr);
    for sql in [
        "CREATE TYPE operand_t AS (x int)",
        "CREATE FUNCTION negative(operand_t) RETURNS int LANGUAGE sql AS 'SELECT -($1).x'",
        "CREATE OPERATOR @- (RIGHTARG = operand_t, FUNCTION = negative)",
        "CREATE FUNCTION prefix_text(text) RETURNS text LANGUAGE sql AS 'SELECT upper($1)'",
        "CREATE OPERATOR @- (RIGHTARG = text, FUNCTION = prefix_text)",
    ] {
        run(&mut s, sql);
    }

    for (sql, oid, expected) in [
        ("SELECT @- row(5)::operand_t", 23_u32, "-5"),
        ("SELECT OPERATOR(public.@-) 'x'::text", 25, "X"),
    ] {
        let mut parse = vec![0];
        parse.extend_from_slice(sql.as_bytes());
        parse.extend_from_slice(&[0, 0, 0]);
        send_msg(&mut s, b'P', &parse);
        send_msg(&mut s, b'D', b"S\0");
        send_msg(&mut s, b'S', b"");
        for replies in [read_until_ready(&mut s), query(&mut s, sql)] {
            let desc = &replies.iter().find(|m| m.ty == b'T').expect(sql).body;
            assert_eq!(&desc[..2], &[0, 1], "{sql}");
            let name_end = desc[2..].iter().position(|n| *n == 0).unwrap() + 2;
            let type_offset = name_end + 1 + 4 + 2;
            let type_oid =
                u32::from_be_bytes(desc[type_offset..type_offset + 4].try_into().unwrap());
            assert_eq!(type_oid, oid, "{sql}");
        }
        assert_eq!(value(&mut s, sql), expected, "{sql}");
    }
}

#[test]
fn a_repeated_catalog_operator_reports_the_failing_occurrence() {
    use crate::e2e_error_position_900::{field, query};
    use crate::e2e_table_locks_920::{spawn, unique_dir};

    let dir = unique_dir();
    let (child, addr) = spawn(&dir);
    let _guard = common::ChildGuard(child);
    let mut s = open(&addr);
    for (sql, failing, symbol) in [
        (
            "SELECT 1 OPERATOR(pg_catalog.+) 2, 'a'::text OPERATOR(pg_catalog.+) 1",
            "OPERATOR(pg_catalog.+) 1",
            "pg_catalog.+",
        ),
        (
            "SELECT '表', 1 OPERATOR(\"pg_catalog\".+) 2, 'a'::text OPERATOR(\"pg_catalog\".+) 1",
            "OPERATOR(\"pg_catalog\".+) 1",
            "pg_catalog.+",
        ),
        (
            "SELECT 'a'::text OPERATOR(pg_catalog.+) 1, 1 OPERATOR(pg_catalog.+) 2",
            "OPERATOR(pg_catalog.+) 1",
            "pg_catalog.+",
        ),
        (
            "SELECT 1 + 2, 'a'::text OPERATOR(pg_catalog.+) 1",
            "OPERATOR(pg_catalog.+) 1",
            "pg_catalog.+",
        ),
        (
            "SELECT 'a'::text + 1, 1 OPERATOR(pg_catalog.+) 2",
            "+ 1",
            "+",
        ),
    ] {
        let position = (sql[..sql.find(failing).unwrap()].chars().count() + 1).to_string();
        let replies = query(&mut s, sql);
        let error = &replies.iter().find(|m| m.ty == b'E').expect(sql).body;
        assert_eq!(field(error, b'C').as_deref(), Some("42883"), "{sql}");
        assert_eq!(
            field(error, b'M').unwrap(),
            format!("operator does not exist: text {symbol} integer"),
            "{sql}"
        );
        assert_eq!(
            field(error, b'P').as_deref(),
            Some(position.as_str()),
            "{sql}"
        );
        assert_eq!(
            field(error, b'H').as_deref(),
            Some(
                "No operator matches the given name and argument types. You might need to add explicit type casts."
            ),
            "{sql}"
        );
    }
}

#[test]
fn a_lowered_symbol_preserves_later_operator_positions_in_prepared_sql() {
    use crate::e2e_error_position_900::{field, read_until_ready, send_msg};
    use crate::e2e_table_locks_920::{spawn, unique_dir};

    let dir = unique_dir();
    let (child, addr) = spawn(&dir);
    let _guard = common::ChildGuard(child);
    let mut s = open(&addr);

    let sql = "SELECT '表', 'abc' OPERATOR(~) 'a', $1 OPERATOR(pg_catalog.+) 2, $2 OPERATOR(pg_catalog.+) 1";
    let mut parse = vec![0];
    parse.extend_from_slice(sql.as_bytes());
    parse.extend_from_slice(&[0, 0, 2]);
    parse.extend_from_slice(&23_u32.to_be_bytes());
    parse.extend_from_slice(&25_u32.to_be_bytes());
    send_msg(&mut s, b'P', &parse);
    send_msg(&mut s, b'S', &[]);
    let replies = read_until_ready(&mut s);
    let error = &replies.iter().find(|m| m.ty == b'E').expect(sql).body;
    let byte = sql.rfind("OPERATOR").unwrap();
    let position = (sql[..byte].chars().count() + 1).to_string();
    assert_eq!(field(error, b'C').as_deref(), Some("42883"), "{sql}");
    assert_eq!(
        field(error, b'M').as_deref(),
        Some("operator does not exist: text pg_catalog.+ integer"),
        "{sql}"
    );
    assert_eq!(
        field(error, b'P').as_deref(),
        Some(position.as_str()),
        "{sql}"
    );
}
