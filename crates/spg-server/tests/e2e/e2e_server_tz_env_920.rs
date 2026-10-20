//! 9.2.0 — the `TZ` a server starts with is its zone, as PostgreSQL's image
//! makes it the zone in postgresql.conf: a session starts in it and RESET
//! returns there, timestamps read in it, pg_settings reports it from the
//! configuration file, a client is told it at startup, and log_timezone
//! follows. A `TZ` nothing reads is the C library's reading of it,
//! `BOGUS0`. SPG read every session in UTC whatever `TZ` said. Expected
//! values are PostgreSQL 18.6's, measured with the same `TZ`.

use std::io::Write;
use std::net::TcpStream;

use crate::common;
use crate::e2e_table_locks_920::{msg, ok, unique_dir};

fn start_in(tz: &str) -> (common::ChildGuard, TcpStream, Option<String>) {
    let dir = unique_dir();
    let (child, addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("d.spgdb"))
        .arg("-")
        .arg_path(&dir.join("d.wal"))
        .with_pgwire()
        .env("TZ", tz)
        .spawn();
    let mut s = common::connect_to(&addrs.pgwire.expect("pgwire"));
    let mut body = 196_608u32.to_be_bytes().to_vec();
    body.extend_from_slice(b"user\0bench\0\0");
    let mut out = ((body.len() + 4) as u32).to_be_bytes().to_vec();
    out.extend_from_slice(&body);
    s.write_all(&out).unwrap();
    let mut told = None;
    loop {
        let (ty, body) = msg(&mut s);
        if ty == b'Z' {
            break;
        }
        let mut parts = body.split(|b| *b == 0).map(String::from_utf8_lossy);
        if ty == b'S' && parts.next().as_deref() == Some("TimeZone") {
            told = parts.next().map(|v| v.into_owned());
        }
    }
    (common::ChildGuard(child), s, told)
}

fn one(s: &mut TcpStream, sql: &str) -> String {
    ok(s, sql).join("\n")
}

#[test]
fn a_named_zone_is_the_servers_zone() {
    if spg_tzif::tz_canonical("Asia/Tokyo").is_none() {
        return;
    }
    let (_child, mut s, told) = start_in("Asia/Tokyo");
    assert_eq!(told.as_deref(), Some("Asia/Tokyo"));
    assert_eq!(one(&mut s, "SHOW timezone"), "Asia/Tokyo");
    assert_eq!(one(&mut s, "SHOW log_timezone"), "Asia/Tokyo");
    let settings = "SELECT setting, boot_val, reset_val, source FROM pg_settings \
                    WHERE name = 'TimeZone'";
    assert_eq!(
        one(&mut s, settings),
        "Asia/Tokyo|GMT|Asia/Tokyo|configuration file"
    );
    let at = "SELECT '2026-07-15 12:00+00'::timestamptz";
    assert_eq!(one(&mut s, at), "2026-07-15 21:00:00+09");
    ok(&mut s, "SET timezone = 'UTC'");
    assert_eq!(one(&mut s, at), "2026-07-15 12:00:00+00");
    ok(&mut s, "RESET timezone");
    assert_eq!(one(&mut s, "SHOW timezone"), "Asia/Tokyo");
    assert_eq!(one(&mut s, at), "2026-07-15 21:00:00+09");
    ok(&mut s, "SET TIME ZONE LOCAL");
    assert_eq!(one(&mut s, "SHOW timezone"), "Asia/Tokyo");
}

#[test]
fn a_posix_string_or_nothing_known() {
    if spg_tzif::tz_canonical("Asia/Tokyo").is_none() {
        return;
    }
    let (_child, mut s, _) = start_in("EST5EDT");
    assert_eq!(one(&mut s, "SHOW timezone"), "EST5EDT");
    let at = "SELECT '2026-07-15 12:00+00'::timestamptz";
    assert_eq!(one(&mut s, at), "2026-07-15 08:00:00-04");
    let (_child, mut s, _) = start_in("Bogus/Zone");
    assert_eq!(one(&mut s, "SHOW timezone"), "BOGUS0");
    assert_eq!(one(&mut s, at), "2026-07-15 12:00:00+00");
}
