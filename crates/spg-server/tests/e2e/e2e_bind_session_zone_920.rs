//! 9.2.0 — a parameter Bind sends is read in the session as PostgreSQL 18.6
//! reads it: a timestamptz without an offset is a wall clock in the time zone
//! in force at Bind, and a parameter declared timestamp, date or timestamptz
//! meets the other kind as a constant of its type does. In an Asia/Tokyo
//! session `WHERE tz = $1` bound '2024-01-01 14:00' matched no row of
//! 05:00 UTC. Expected values are what PostgreSQL 18.6 answered.

use crate::common;
use crate::e2e_pg_extended::{
    PgMessage, cells, local_spawn, open, read_until_ready, send_msg, send_query, unique_tmpdir,
};

fn cstr(b: &mut Vec<u8>, s: &str) {
    b.extend_from_slice(s.as_bytes());
    b.push(0);
}

/// Parse `sql` as `name` with parameter types `oids`, then Sync.
pub(crate) fn parse(s: &mut std::net::TcpStream, name: &str, sql: &str, oids: &[u32]) {
    let mut b = Vec::new();
    cstr(&mut b, name);
    cstr(&mut b, sql);
    b.extend_from_slice(&(oids.len() as u16).to_be_bytes());
    for o in oids {
        b.extend_from_slice(&o.to_be_bytes());
    }
    send_msg(s, b'P', &b);
    send_msg(s, b'S', &[]);
    read_until_ready(s);
}

/// Bind `params` to statement `name` (all text, or all binary), execute, and
/// the first row's cells as text or the error message.
pub(crate) fn run(
    s: &mut std::net::TcpStream,
    name: &str,
    params: &[&[u8]],
    binary: bool,
) -> String {
    let mut b = Vec::new();
    cstr(&mut b, "");
    cstr(&mut b, name);
    b.extend_from_slice(&1u16.to_be_bytes());
    b.extend_from_slice(&u16::from(binary).to_be_bytes());
    b.extend_from_slice(&(params.len() as u16).to_be_bytes());
    for p in params {
        b.extend_from_slice(&(p.len() as i32).to_be_bytes());
        b.extend_from_slice(p);
    }
    b.extend_from_slice(&0u16.to_be_bytes());
    send_msg(s, b'B', &b);
    let mut e = Vec::new();
    cstr(&mut e, "");
    e.extend_from_slice(&0i32.to_be_bytes());
    send_msg(s, b'E', &e);
    send_msg(s, b'S', &[]);
    answer(&read_until_ready(s))
}

fn answer(msgs: &[PgMessage]) -> String {
    if let Some(e) = msgs.iter().find(|m| m.ty == b'E') {
        return String::from_utf8_lossy(&e.body).into_owned();
    }
    match msgs.iter().find(|m| m.ty == b'D') {
        Some(row) => cells(&row.body)
            .into_iter()
            .map(|c| c.map_or("NULL".into(), |c| String::from_utf8_lossy(&c).into_owned()))
            .collect::<Vec<_>>()
            .join("|"),
        None => String::new(),
    }
}

pub(crate) fn query(s: &mut std::net::TcpStream, sql: &str) -> String {
    send_query(s, sql);
    answer(&read_until_ready(s))
}

/// One statement prepared with `oids`, bound as text with `params`.
pub(crate) fn text(
    s: &mut std::net::TcpStream,
    sql: &str,
    oids: &[u32],
    params: &[&str],
) -> String {
    parse(s, "", sql, oids);
    let params: Vec<&[u8]> = params.iter().map(|p| p.as_bytes()).collect();
    run(s, "", &params, false)
}

/// Microseconds since 2000-01-01 of 2024-01-01 at `hour`:00, binary timestamp form.
fn binary_at(hour: i64) -> [u8; 8] {
    (757_382_400_000_000 + hour * 3_600_000_000).to_be_bytes()
}

#[test]
fn a_bound_timestamptz_reads_the_session_zone() {
    let dir = unique_tmpdir();
    let (raw, addrs) = local_spawn(&dir.join("spg.db"));
    let _guard = common::ChildGuard(raw);
    let mut s = open(addrs.pgwire.as_ref().unwrap());
    for sql in [
        "SET TIME ZONE 'Asia/Tokyo'",
        "CREATE TABLE w (tz timestamptz, ts timestamp)",
        "INSERT INTO w VALUES ('2024-01-01 05:00+00', '2024-01-01 10:00')",
    ] {
        assert_eq!(query(&mut s, sql), "", "{sql}");
    }
    let eq = "SELECT count(*) FROM w WHERE tz = $1";
    let on_ts = "SELECT count(*) FROM w WHERE ts = $1";
    let cases: &[(&str, &[u32], &[&str], &str)] = &[
        (eq, &[], &["2024-01-01 14:00"], "1"),
        (eq, &[1184], &["2024-01-01 14:00"], "1"),
        (eq, &[1114], &["2024-01-01 14:00"], "1"),
        (eq, &[1184], &["2024-01-01 05:00+00"], "1"),
        (eq, &[0], &["2024-01-01 00:00 America/New_York"], "1"),
        (
            "SELECT $1::text",
            &[1184],
            &["2024-01-01 14:00"],
            "2024-01-01 14:00:00+09",
        ),
        (
            "SELECT max(tz) - $1 FROM w",
            &[],
            &["2024-01-01 14:00"],
            "00:00:00",
        ),
        // beside a timestamp the wall clock stays, offset or not
        (on_ts, &[], &["2024-01-01 10:00"], "1"),
        (on_ts, &[1114], &["2024-01-01 10:00+05"], "1"),
        // and a timestamptz beside a timestamp reads the timestamp in the zone
        (on_ts, &[1184], &["2024-01-01 19:00"], "0"),
        (on_ts, &[1184], &["2024-01-01 10:00"], "1"),
        (
            "SELECT $1, $2, $3",
            &[1114, 1184, 1082],
            &["2024-06-04 09:00+05", "2024-06-04 09:00", "2024-06-04"],
            "2024-06-04 09:00:00|2024-06-04 09:00:00+09|2024-06-04",
        ),
    ];
    for (sql, oids, params, want) in cases {
        assert_eq!(
            text(&mut s, sql, oids, params),
            *want,
            "{sql} {oids:?} {params:?}"
        );
    }
    parse(&mut s, "", eq, &[1184]);
    assert_eq!(run(&mut s, "", &[&binary_at(5)], true), "1");
    parse(&mut s, "", eq, &[1114]);
    assert_eq!(run(&mut s, "", &[&binary_at(14)], true), "1");

    // written through a parameter, the instant the zone names
    let ins = "INSERT INTO w VALUES ($1, $2)";
    for (oids, params) in [
        (&[0u32, 0][..], ["2024-06-02 09:00", "2024-06-02 09:00+05"]),
        (&[1114, 1184], ["2024-06-04 09:00", "2024-06-04 09:00+00"]),
    ] {
        assert_eq!(text(&mut s, ins, oids, &params), "");
    }
    let upd = "UPDATE w SET tz = $1 WHERE ts = $2";
    assert_eq!(
        text(
            &mut s,
            upd,
            &[1184, 0],
            &["2024-06-03 09:00", "2024-06-02 09:00"]
        ),
        ""
    );
    assert_eq!(
        query(
            &mut s,
            "SELECT tz::text || ' ' || ts::text FROM w WHERE ts > '2024-02-01' ORDER BY ts"
        ),
        "2024-06-03 09:00:00+09 2024-06-02 09:00:00"
    );
    assert_eq!(
        query(
            &mut s,
            "SELECT count(*) FROM w WHERE tz = '2024-06-04 09:00' AND ts = '2024-06-04 18:00'"
        ),
        "1"
    );

    // the zone in force at Bind, not at Parse; a summer reading in its summer offset
    parse(&mut s, "q", eq, &[]);
    assert_eq!(query(&mut s, "SET TIME ZONE 'America/New_York'"), "");
    assert_eq!(run(&mut s, "q", &[b"2024-01-01 00:00"], false), "1");
    assert_eq!(run(&mut s, "q", &[b"2024-01-01 14:00"], false), "0");
    assert_eq!(
        query(
            &mut s,
            "UPDATE w SET tz = '2024-07-01 16:00+00' WHERE ts = '2024-01-01 10:00'"
        ),
        ""
    );
    assert_eq!(run(&mut s, "q", &[b"2024-07-01 12:00"], false), "1");
    // DateStyle orders the fields a parameter is read by
    assert_eq!(query(&mut s, "SET datestyle = 'ISO, DMY'"), "");
    assert_eq!(
        text(&mut s, "SELECT $1::text", &[1184], &["01/07/2024 12:00"]),
        "2024-07-01 12:00:00-04"
    );
    assert_eq!(
        text(&mut s, "SELECT $1::text", &[1082], &["01/07/2024"]),
        "2024-07-01"
    );
}
