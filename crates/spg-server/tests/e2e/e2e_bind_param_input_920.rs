//! 9.2.0 — a text parameter is read as its type at Bind, as PostgreSQL
//! 18.6 reads it: a value the type does not take is refused there, in the
//! type's own words, with the parameter named in the context.
//!
//! `WHERE d = $1` bound `'3'` read the 3 as an integer and failed at
//! Execute with `operator does not exist: date = integer`; `'70000'` for
//! a smallint said `invalid input syntax` where PostgreSQL says it is out
//! of range; `d = 'today'` refused the word over a table with rows.

use std::collections::HashMap;

use crate::common;
use crate::e2e_pg_extended::{
    PgMessage, local_spawn, open, read_until_ready, send_bind_text, send_execute, send_parse,
    send_query, send_sync, unique_tmpdir,
};

/// The error's fields by code, if `msgs` hold one.
fn error(msgs: &[PgMessage]) -> Option<HashMap<u8, String>> {
    let e = msgs.iter().find(|m| m.ty == b'E')?;
    let fields = e.body.split(|b| *b == 0).filter(|f| !f.is_empty());
    Some(
        fields
            .map(|f| (f[0], String::from_utf8_lossy(&f[1..]).into_owned()))
            .collect(),
    )
}

fn rows(msgs: &[PgMessage]) -> usize {
    msgs.iter().filter(|m| m.ty == b'D').count()
}

/// Parse `sql`, bind `param` as text, execute.
fn bound(s: &mut std::net::TcpStream, sql: &str, param: &str) -> Vec<PgMessage> {
    send_parse(s, "", sql);
    send_bind_text(s, "", "", &[param]);
    send_execute(s, "");
    send_sync(s);
    read_until_ready(s)
}

fn refused(msgs: &[PgMessage], code: &str, message: &str) {
    let e = error(msgs).unwrap_or_else(|| panic!("not refused: {message}"));
    assert_eq!(e[&b'C'], code, "{message}");
    assert_eq!(e[&b'M'], message);
    assert!(
        e[&b'W'].ends_with("unnamed portal parameter $1 = '...'"),
        "{e:?}"
    );
}

#[test]
fn a_text_parameter_is_read_as_its_type_at_bind() {
    let dir = unique_tmpdir();
    let (raw, addrs) = local_spawn(&dir.join("spg.db"));
    let _guard = common::ChildGuard(raw);
    let mut s = open(addrs.pgwire.as_ref().unwrap());
    send_query(
        &mut s,
        "CREATE TABLE t (i int, h smallint, d date, j jsonb)",
    );
    read_until_ready(&mut s);
    send_query(&mut s, "INSERT INTO t VALUES (1, 1, current_date, '{}')");
    read_until_ready(&mut s);

    let date = "SELECT i FROM t WHERE d = $1";
    refused(
        &bound(&mut s, date, "3"),
        "22007",
        "invalid input syntax for type date: \"3\"",
    );
    let int = "SELECT i FROM t WHERE i = $1";
    refused(
        &bound(&mut s, int, "1.5"),
        "22P02",
        "invalid input syntax for type integer: \"1.5\"",
    );
    let small = "SELECT i FROM t WHERE h = $1";
    refused(
        &bound(&mut s, small, "70000"),
        "22003",
        "value \"70000\" is out of range for type smallint",
    );
    // a context the value's own error has comes first
    let json = bound(&mut s, "SELECT i FROM t WHERE j = $1", "{\"a\":");
    let e = error(&json).unwrap();
    assert_eq!(
        e[&b'W'],
        "JSON data, line 1: {\"a\":\nunnamed portal parameter $1 = '...'"
    );

    // what the type takes is taken, a relative word against the clock
    for (sql, param) in [(int, "0x1"), (int, " 1 "), (small, "1_0"), (date, "today")] {
        let msgs = bound(&mut s, sql, param);
        assert_eq!(error(&msgs), None, "{sql} {param}");
        let want = usize::from(param != "1_0");
        assert_eq!(rows(&msgs), want, "{sql} {param}");
    }
    send_query(&mut s, "SELECT i FROM t WHERE d = 'today'");
    let msgs = read_until_ready(&mut s);
    assert_eq!(error(&msgs), None);
    assert_eq!(rows(&msgs), 1);

    // the same refusals in SQL, under the literal
    for (sql, code, message) in [
        (
            "SELECT '70000'::smallint",
            "22003",
            "value \"70000\" is out of range for type smallint",
        ),
        (
            "SELECT '3000000000'::int",
            "22003",
            "value \"3000000000\" is out of range for type integer",
        ),
        (
            "INSERT INTO t (d) VALUES ('3')",
            "22007",
            "invalid input syntax for type date: \"3\"",
        ),
    ] {
        send_query(&mut s, sql);
        let e = error(&read_until_ready(&mut s)).unwrap();
        assert_eq!(
            (e[&b'C'].as_str(), e[&b'M'].as_str()),
            (code, message),
            "{sql}"
        );
        let at = sql.find('\'').unwrap() + 1;
        assert_eq!(e[&b'P'], at.to_string(), "{sql}");
    }
}

#[test]
fn bigint_text_parameters_accept_the_signed_decimal_minimum() {
    let dir = unique_tmpdir();
    let (raw, addrs) = local_spawn(&dir.join("spg.db"));
    let _guard = common::ChildGuard(raw);
    let mut s = open(addrs.pgwire.as_ref().unwrap());
    for sql in ["SELECT $1::bigint", "SELECT $1::text::bigint"] {
        let msgs = bound(&mut s, sql, "  -0009223372036854775808  ");
        assert_eq!(error(&msgs), None, "{sql}");
        assert_eq!(rows(&msgs), 1, "{sql}");
        let row = msgs.iter().find(|m| m.ty == b'D').unwrap();
        assert_eq!(&row.body[..6], &[0, 1, 0, 0, 0, 20]);
        assert_eq!(&row.body[6..], i64::MIN.to_string().as_bytes());
    }
    refused(
        &bound(&mut s, "SELECT $1::bigint", "-9223372036854775809"),
        "22003",
        "value \"-9223372036854775809\" is out of range for type bigint",
    );
    refused(
        &bound(&mut s, "SELECT $1::bigint", "-x"),
        "22P02",
        "invalid input syntax for type bigint: \"-x\"",
    );
}
