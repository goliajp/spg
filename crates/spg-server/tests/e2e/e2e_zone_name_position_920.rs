//! 9.2.0 — a timestamp literal naming a zone that does not exist is
//! refused under that literal, the zone lowercased, as PostgreSQL 18.6
//! refuses it; AT TIME ZONE names it as written and draws no caret. A
//! timestamp out of range is under its literal too, and AT TIME ZONE's
//! missing overload under its AT.

use crate::common;
use crate::e2e_pg_extended::{local_spawn, open, read_until_ready, send_query, unique_tmpdir};

/// The message and position of the error `sql` draws.
pub(crate) fn error(s: &mut std::net::TcpStream, sql: &str) -> (String, Option<usize>) {
    send_query(s, sql);
    let msgs = read_until_ready(s);
    let err = msgs
        .iter()
        .find(|m| m.ty == b'E')
        .unwrap_or_else(|| panic!("{sql}: no error"));
    let field = |code: u8| {
        err.body
            .split(|b| *b == 0)
            .find(|f| f.first() == Some(&code))
            .map(|f| String::from_utf8_lossy(&f[1..]).into_owned())
    };
    (
        field(b'M').unwrap_or_default(),
        field(b'P').map(|p| p.parse().unwrap()),
    )
}

#[test]
fn an_unknown_zone_in_a_literal_is_refused_under_it() {
    let dir = unique_tmpdir();
    let (raw, addrs) = local_spawn(&dir.join("spg.db"));
    let _guard = common::ChildGuard(raw);
    let mut s = open(addrs.pgwire.as_ref().unwrap());
    send_query(&mut s, "CREATE TABLE tzu (id int, t timestamptz)");
    read_until_ready(&mut s);
    for sql in [
        "INSERT INTO tzu VALUES (6, '2026-01-01 12:00 Bogus/Zone')",
        "SELECT '2026-01-01 12:00 Bogus/Zone'::timestamptz",
        "SELECT '2026-01-01 12:00 Bogus/Zone'::timestamp",
    ] {
        let at = sql.find('\'').unwrap() + 1;
        assert_eq!(
            error(&mut s, sql),
            (
                String::from("time zone \"bogus/zone\" not recognized"),
                Some(at)
            ),
            "{sql}"
        );
    }
    let sql = "INSERT INTO tzu VALUES (8, '294277-01-01 00:00')";
    assert_eq!(
        error(&mut s, sql),
        (
            String::from("timestamp out of range: \"294277-01-01 00:00\""),
            Some(sql.find('\'').unwrap() + 1)
        )
    );
    // AT TIME ZONE over a text is the catalog's call, under its AT
    send_query(
        &mut s,
        "CREATE TABLE tzx (x text); INSERT INTO tzx VALUES ('a')",
    );
    read_until_ready(&mut s);
    let sql = "SELECT x AT TIME ZONE 'JST' FROM tzx";
    let (msg, at) = error(&mut s, sql);
    assert_eq!(
        (msg.as_str(), at),
        (
            "function pg_catalog.timezone(unknown, text) does not exist",
            Some(sql.find(" AT ").unwrap() + 2)
        )
    );
    assert_eq!(
        error(&mut s, "SELECT now() AT TIME ZONE 'Bogus/Zone'"),
        (
            String::from("time zone \"Bogus/Zone\" not recognized"),
            None
        )
    );
}
