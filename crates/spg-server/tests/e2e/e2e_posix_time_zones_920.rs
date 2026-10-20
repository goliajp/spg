//! 9.2.0 — time-zone names as PostgreSQL 18.6 reads them. A name no zone
//! file has is a POSIX TZ string (`EST5EDT`, `CET-1CEST,M3.5.0,M10.5.0/3`),
//! shown upper-cased, a daylight-saving name without rules taking the US
//! ones; SET, set_config and AT TIME ZONE all take it. set_config answers
//! the spelling SET stores. The server's zone is the one PostgreSQL's
//! image is configured with, Etc/UTC, for SHOW, pg_settings, RESET and the
//! TimeZone a client is told at startup; log_timezone too. SPG refused
//! every POSIX string with daylight saving, set_config answered the value
//! as written, and the server's zone read UTC.

use std::io::Write;
use std::net::TcpStream;

use crate::e2e_drop_column_920::start;
use crate::e2e_table_locks_920::{msg, q, spawn, unique_dir};

/// Each statement's answer against PostgreSQL's: rows `|`-joined, an
/// error as `CODE message` (its first line), a command tag as success.
fn check(s: &mut TcpStream, cases: &[(&str, &str)]) {
    for (sql, want) in cases {
        let got = q(s, sql);
        if let Some(e) = want.strip_prefix("ERROR:  ") {
            let first = e.lines().next().unwrap_or(e).replacen(": ", " ", 1);
            assert_eq!(got.as_ref().err(), Some(&first), "{sql}");
            continue;
        }
        let rows = got.unwrap_or_else(|e| panic!("{sql}: {e}"));
        let is_tag = want.chars().all(|c| c.is_ascii_uppercase() || c == ' ');
        if !(is_tag && rows.is_empty()) {
            assert_eq!(rows.join("\n"), *want, "{sql}");
        }
    }
}

/// The legacy names (`Zulu`, `Japan`, …) only some hosts' tzdata keeps.
fn host_reads_only_modern_names() -> bool {
    spg_tzif::tz_canonical("Europe/Moscow").is_some() && spg_tzif::tz_canonical("Zulu").is_none()
}

#[test]
fn a_posix_string_names_a_zone() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    if spg_tzif::tz_canonical("Europe/Moscow").is_some() {
        check(&mut s, POSIX_ZONES);
        check(&mut s, SET_CONFIG);
    }
    if host_reads_only_modern_names() {
        check(&mut s, CANONICAL_NAMES);
    }
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn a_client_is_told_the_servers_zone_at_startup() {
    let dir = unique_dir();
    let (mut child, addr) = spawn(&dir);
    let mut s = crate::common::connect_to(&addr);
    let mut body = 196_608u32.to_be_bytes().to_vec();
    body.extend_from_slice(b"user\0bench\0\0");
    let mut out = ((body.len() + 4) as u32).to_be_bytes().to_vec();
    out.extend_from_slice(&body);
    s.write_all(&out).unwrap();
    let mut zone = None;
    loop {
        let (ty, body) = msg(&mut s);
        if ty == b'Z' {
            break;
        }
        let mut parts = body.split(|b| *b == 0).map(String::from_utf8_lossy);
        if ty == b'S' && parts.next().as_deref() == Some("TimeZone") {
            zone = parts.next().map(|v| v.into_owned());
        }
    }
    assert_eq!(zone.as_deref(), Some("Etc/UTC"));
    child.kill().unwrap();
    child.wait().unwrap();
}

#[test]
fn the_server_zone_is_postgres_images_zone() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    check(&mut s, SERVER_ZONE);
    child.kill().unwrap();
    child.wait().unwrap();
}

const POSIX_ZONES: &[(&str, &str)] = &[
    ("SET timezone = 'est5edt'", "SET"),
    ("SHOW timezone", "EST5EDT"),
    (
        "SELECT '2026-01-15 12:00+00'::timestamptz, '2026-07-15 12:00+00'::timestamptz, '2026-03-08 06:59:59+00'::timestamptz, '2026-03-08 07:00:00+00'::timestamptz",
        "2026-01-15 07:00:00-05|2026-07-15 08:00:00-04|2026-03-08 01:59:59-05|2026-03-08 03:00:00-04",
    ),
    (
        "SELECT to_char('2026-07-15 12:00+00'::timestamptz, 'TZ OF')",
        "EDT -04",
    ),
    ("SET timezone = 'cet-1cest'", "SET"),
    ("SHOW timezone", "CET-1CEST"),
    (
        "SELECT '2026-01-15 12:00+00'::timestamptz, '2026-07-15 12:00+00'::timestamptz",
        "2026-01-15 13:00:00+01|2026-07-15 14:00:00+02",
    ),
    ("SET timezone = 'CET-1CEST,M3.5.0,M10.5.0/3'", "SET"),
    ("SHOW timezone", "CET-1CEST,M3.5.0,M10.5.0/3"),
    (
        "SELECT '2026-03-29 00:59:59+00'::timestamptz, '2026-03-29 01:00:00+00'::timestamptz, '2026-10-25 00:59:59+00'::timestamptz, '2026-10-25 01:00:00+00'::timestamptz",
        "2026-03-29 01:59:59+01|2026-03-29 03:00:00+02|2026-10-25 02:59:59+02|2026-10-25 02:00:00+01",
    ),
    ("SET timezone = 'EST5EDT4'", "SET"),
    ("SHOW timezone", "EST5EDT4"),
    ("SET timezone = 'XYZ5'", "SET"),
    ("SHOW timezone", "XYZ5"),
    (
        "SET timezone = 'abc'",
        "ERROR:  22023: invalid value for parameter \"TimeZone\": \"abc\"",
    ),
    (
        "SET timezone = 'EST5EDT,M3.2.0'",
        "ERROR:  22023: invalid value for parameter \"TimeZone\": \"EST5EDT,M3.2.0\"",
    ),
    ("SET timezone = '<-03>3<-02>,M3.5.0/-2,M10.5.0/-1'", "SET"),
    ("SHOW timezone", "<-03>3<-02>,M3.5.0/-2,M10.5.0/-1"),
    (
        "SELECT '2026-07-15 12:00+00'::timestamptz",
        "2026-07-15 10:00:00-02",
    ),
    ("SELECT set_config('timezone', 'est5edt', false)", "EST5EDT"),
    ("SELECT now() AT TIME ZONE 'EST5EDT' IS NOT NULL", "t"),
    (
        "SELECT '2026-07-15 12:00+00'::timestamptz AT TIME ZONE 'est5edt'",
        "2026-07-15 08:00:00",
    ),
    (
        "SELECT '2026-07-15 12:00'::timestamp AT TIME ZONE 'EST5EDT'",
        "2026-07-15 12:00:00-04",
    ),
];
const CANONICAL_NAMES: &[(&str, &str)] = &[
    ("SET timezone = 'utc'", "SET"),
    ("SHOW timezone", "UTC"),
    ("SET timezone = 'UTC'", "SET"),
    ("SHOW timezone", "UTC"),
    ("SET timezone = 'Utc'", "SET"),
    ("SHOW timezone", "UTC"),
    ("SET timezone = 'gmt'", "SET"),
    ("SHOW timezone", "GMT"),
    ("SET timezone = 'GMT'", "SET"),
    ("SHOW timezone", "GMT"),
    ("SET timezone = 'Etc/UTC'", "SET"),
    ("SHOW timezone", "Etc/UTC"),
    ("SET timezone = 'etc/utc'", "SET"),
    ("SHOW timezone", "Etc/UTC"),
    ("SET timezone = 'asia/tokyo'", "SET"),
    ("SHOW timezone", "Asia/Tokyo"),
    ("SET timezone = 'Asia/Tokyo'", "SET"),
    ("SHOW timezone", "Asia/Tokyo"),
    ("SET timezone = 'ASIA/TOKYO'", "SET"),
    ("SHOW timezone", "Asia/Tokyo"),
    ("SET timezone = 'america/new_york'", "SET"),
    ("SHOW timezone", "America/New_York"),
    (
        "SET timezone = 'Zulu'",
        "ERROR:  22023: invalid value for parameter \"TimeZone\": \"Zulu\"",
    ),
    ("SHOW timezone", "America/New_York"),
    (
        "SET timezone = 'zulu'",
        "ERROR:  22023: invalid value for parameter \"TimeZone\": \"zulu\"",
    ),
    ("SHOW timezone", "America/New_York"),
    (
        "SET timezone = 'UCT'",
        "ERROR:  22023: invalid value for parameter \"TimeZone\": \"UCT\"",
    ),
    ("SHOW timezone", "America/New_York"),
    (
        "SET timezone = 'Universal'",
        "ERROR:  22023: invalid value for parameter \"TimeZone\": \"Universal\"",
    ),
    ("SHOW timezone", "America/New_York"),
    (
        "SET timezone = 'Japan'",
        "ERROR:  22023: invalid value for parameter \"TimeZone\": \"Japan\"",
    ),
    ("SHOW timezone", "America/New_York"),
    (
        "SET timezone = 'japan'",
        "ERROR:  22023: invalid value for parameter \"TimeZone\": \"japan\"",
    ),
    ("SHOW timezone", "America/New_York"),
    ("SET timezone = '+09'", "SET"),
    ("SHOW timezone", "<+09>-09"),
    ("SET timezone = '-03:30'", "SET"),
    ("SHOW timezone", "-03:30"),
    ("SET timezone = '5'", "SET"),
    ("SHOW timezone", "<+05>-05"),
    ("SET timezone = '-8'", "SET"),
    ("SHOW timezone", "<-08>+08"),
    ("SET timezone = '9.5'", "SET"),
    ("SHOW timezone", "<+09:30>-09:30"),
    ("SET timezone = '+05:30'", "SET"),
    ("SHOW timezone", "+05:30"),
    ("SET timezone = 'UTC+3'", "SET"),
    ("SHOW timezone", "UTC+3"),
    ("SET timezone = 'EST5EDT'", "SET"),
    ("SHOW timezone", "EST5EDT"),
    ("SET timezone = 'est5edt'", "SET"),
    ("SHOW timezone", "EST5EDT"),
    ("SET timezone = 'PST8PDT'", "SET"),
    ("SHOW timezone", "PST8PDT"),
    ("SET timezone = '<+09>-9'", "SET"),
    ("SHOW timezone", "<+09>-9"),
    ("SET timezone = 'JST-9'", "SET"),
    ("SHOW timezone", "JST-9"),
    ("SET timezone = 'GMT+0'", "SET"),
    ("SHOW timezone", "GMT+0"),
    ("SET timezone = 'posixrules'", "SET"),
    ("SHOW timezone", "posixrules"),
    ("SET timezone = 'Etc/GMT-14'", "SET"),
    ("SHOW timezone", "Etc/GMT-14"),
    ("SET timezone = 'etc/gmt+5'", "SET"),
    ("SHOW timezone", "Etc/GMT+5"),
    ("SELECT set_config('timezone', 'utc', false)", "UTC"),
    (
        "SELECT set_config('timezone', 'asia/tokyo', false)",
        "Asia/Tokyo",
    ),
    (
        "SELECT set_config('timezone', 'Zulu', false)",
        "ERROR:  22023: invalid value for parameter \"TimeZone\": \"Zulu\"",
    ),
    ("SELECT set_config('timezone', '5', false)", "<+05>-05"),
    ("SET TIME ZONE 'utc'", "SET"),
    ("SHOW timezone", "UTC"),
    ("SET TIME ZONE 5", "SET"),
    ("SHOW timezone", "<+05>-05"),
    ("SET TIME ZONE INTERVAL '+02:30' HOUR TO MINUTE", "SET"),
    ("SHOW timezone", "<+02:30>-02:30"),
];
const SERVER_ZONE: &[(&str, &str)] = &[
    ("SHOW timezone", "Etc/UTC"),
    (
        "SELECT setting, reset_val, source FROM pg_settings WHERE name = 'TimeZone'",
        "Etc/UTC|Etc/UTC|configuration file",
    ),
    ("SET timezone = 'Asia/Tokyo'", "SET"),
    ("SHOW timezone", "Asia/Tokyo"),
    ("RESET timezone", "RESET"),
    ("SHOW timezone", "Etc/UTC"),
    ("SET TIME ZONE LOCAL", "SET"),
    ("SHOW timezone", "Etc/UTC"),
    ("SET timezone TO DEFAULT", "SET"),
    ("SHOW timezone", "Etc/UTC"),
    ("SHOW log_timezone", "Etc/UTC"),
    ("SELECT current_setting('log_timezone')", "Etc/UTC"),
    (
        "SELECT setting, boot_val, reset_val, source FROM pg_settings WHERE name = 'log_timezone'",
        "Etc/UTC|GMT|Etc/UTC|configuration file",
    ),
];

/// set_config answers what SET would store, measured on PostgreSQL 18.6.
const SET_CONFIG: &[(&str, &str)] = &[
    ("SELECT set_config('timezone', 'utc', false)", "UTC"),
    (
        "SELECT set_config('timezone', 'asia/tokyo', false)",
        "Asia/Tokyo",
    ),
    ("SELECT set_config('timezone', '5', false)", "<+05>-05"),
    ("SELECT set_config('timezone', 'est5edt', false)", "EST5EDT"),
];
