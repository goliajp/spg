//! 9.2.0 — values at the ends of the date and timestamp ranges, as on
//! PostgreSQL 18.6. SPG refused or misread instants it holds when the
//! arithmetic passed through a wall clock or day count near an i64's end
//! (a Tokyo reading of the last instant, an interval step, a date
//! compared with a timestamp), took days PostgreSQL refuses (`make_date`,
//! `to_date`, `date - 1` past the first day), and crashed on several of
//! them. SPG's last timestamp is 294247-01-10 04:00:54.775806 UTC, earlier
//! than PostgreSQL's; values past it stay refused and are not tested here.

use crate::e2e_drop_column_920::{one, start};
use crate::e2e_error_position_900::{PgMessage, field, read_until_ready, refused, send_msg};
use crate::e2e_table_locks_920::{ok, unique_dir};
use std::net::TcpStream;

pub(crate) const LAST: &str = "'294247-01-10 04:00:54.775806+00'::timestamptz";

pub(crate) fn answers(s: &mut TcpStream, cases: &[(&str, &str)]) {
    for (sql, want) in cases {
        assert_eq!(one(s, sql), *want, "{sql}");
    }
}

fn refusals(s: &mut TcpStream, cases: &[(&str, &str, &str)]) {
    for (sql, code, message) in cases {
        let (c, m, _) = refused(s, sql);
        assert_eq!((c.as_str(), m.as_str()), (*code, *message), "{sql}");
    }
}

#[test]
fn the_last_instant_read_in_a_zone_east_of_utc() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    ok(&mut s, "SET TIME ZONE 'Asia/Tokyo'");
    answers(
        &mut s,
        &[
            (&format!("SELECT extract(hour from {LAST})"), "13"),
            (&format!("SELECT extract(year from {LAST})"), "294247"),
            (&format!("SELECT {LAST}::timetz"), "13:00:54.775806+09"),
            (
                &format!("SELECT date_trunc('hour', {LAST})"),
                "294247-01-10 13:00:00+09",
            ),
            (
                "SELECT '294247-01-09 03:00:54.775806+00'::timestamptz + interval '1 day'",
                "294247-01-10 12:00:54.775806+09",
            ),
            (
                "SELECT '294246-12-10 03:00:54.775806+00'::timestamptz + interval '1 month'",
                "294247-01-10 12:00:54.775806+09",
            ),
            (
                "SELECT date '294247-01-10' + timetz '13:00:54.775806+09'",
                "294247-01-10 13:00:54.775806+09",
            ),
            (
                "SELECT to_timestamp('294247-01-10 13:00:54', 'YYYY-MM-DD HH24:MI:SS')",
                "294247-01-10 13:00:54+09",
            ),
        ],
    );
}

#[test]
fn values_near_the_ends_are_answered() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    ok(&mut s, "SET TIME ZONE 'UTC'");
    answers(
        &mut s,
        &[
            (
                "SELECT '294247-01-10 04:00:54.4'::timestamp(0)",
                "294247-01-10 04:00:54",
            ),
            (
                "SELECT '4714-11-23 23:59:59.9999996 BC'::timestamp",
                "4714-11-24 00:00:00 BC",
            ),
            (
                "SELECT date '294247-01-11' > timestamp '294247-01-10 04:00:54.775806'",
                "t",
            ),
            ("SELECT date '294277-01-01' = timestamp 'infinity'", "f"),
            (
                "SELECT date '5874897-12-31' < timestamp '294247-01-10'",
                "f",
            ),
            (
                "SELECT make_timestamptz(294247, 1, 10, 5, 0, 54.775806, '+01')",
                "294247-01-10 04:00:54.775806+00",
            ),
            (
                "SELECT to_date('4714-11-24 BC', 'YYYY-MM-DD BC')",
                "4714-11-24 BC",
            ),
            (
                "SELECT to_date('5874897-12-31', 'YYYY-MM-DD')",
                "5874897-12-31",
            ),
            (
                "SELECT to_timestamp('294247-01-10 04:00:54', 'YYYY-MM-DD HH24:MI:SS')",
                "294247-01-10 04:00:54+00",
            ),
            (
                "SELECT to_timestamp('4714-11-24 00:00:00 BC', 'YYYY-MM-DD HH24:MI:SS BC')",
                "4714-11-24 00:00:00+00 BC",
            ),
            (
                "SELECT extract(julian from timestamp '294247-01-10 04:00:54.775806')",
                "109192579.16730064590277777778",
            ),
            (
                "SELECT extract(julian from timestamp '4714-11-24 00:00:00.000001 BC')",
                "0.0000000000115740740740740741",
            ),
        ],
    );
}

#[test]
fn values_past_the_ends_are_refused() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    ok(&mut s, "SET TIME ZONE 'UTC'");
    let date_ts = "date out of range for timestamp";
    let ts = "timestamp out of range";
    refusals(
        &mut s,
        &[
            ("SELECT date '294277-01-01'::timestamp", "22008", date_ts),
            ("SELECT date '5874897-12-31'::timestamp", "22008", date_ts),
            (
                "SELECT date_part('year', date '5874897-12-31')",
                "22008",
                date_ts,
            ),
            (
                "SELECT to_char(date '5874897-12-31', 'YYYY')",
                "22008",
                date_ts,
            ),
            (
                "SELECT date '4714-11-24 BC' + timetz '00:00+01'",
                "22008",
                date_ts,
            ),
            (
                "SELECT date '4714-11-24 BC' - 1",
                "22008",
                "date out of range",
            ),
            (
                "SELECT date '5874897-12-31' + 1",
                "22008",
                "date out of range",
            ),
            (
                "SELECT date_trunc('year', timestamp '4714-11-24 BC')",
                "22008",
                ts,
            ),
            (
                "SELECT date_trunc('millennium', timestamp '4714-11-24 BC')",
                "22008",
                ts,
            ),
            (
                "SELECT make_date(-4714, 11, 23)",
                "22008",
                "date out of range: -4713-11-23",
            ),
            (
                "SELECT make_date(5874898, 1, 1)",
                "22008",
                "date out of range: 5874898-01-01",
            ),
            (
                "SELECT to_date('4714-11-23 BC', 'YYYY-MM-DD BC')",
                "22008",
                "date out of range: \"4714-11-23 BC\"",
            ),
            (
                "SELECT to_date('5874898-01-01', 'YYYY-MM-DD')",
                "22008",
                "date out of range: \"5874898-01-01\"",
            ),
            (
                "SELECT to_timestamp('4714-11-23 23:59:59 BC', 'YYYY-MM-DD HH24:MI:SS BC')",
                "22008",
                ts,
            ),
            (
                "SELECT to_timestamp(-210866803200.5)",
                "22008",
                "timestamp out of range: \"-2.10867e+11\"",
            ),
            (
                "SELECT to_timestamp(9224318016000)",
                "22008",
                "timestamp out of range: \"9.22432e+12\"",
            ),
        ],
    );
}

#[test]
fn a_numeric_zone_given_to_make_timestamptz_is_east_of_utc() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    ok(&mut s, "SET TIME ZONE 'UTC'");
    answers(
        &mut s,
        &[
            (
                "SELECT make_timestamptz(2020, 1, 1, 5, 0, 0, '+01')",
                "2020-01-01 04:00:00+00",
            ),
            (
                "SELECT make_timestamptz(2020, 1, 1, 5, 0, 0, '-01:30')",
                "2020-01-01 06:30:00+00",
            ),
            (
                "SELECT make_timestamptz(2020, 1, 1, 5, 0, 0, '+0130')",
                "2020-01-01 03:30:00+00",
            ),
            (
                "SELECT make_timestamptz(2020, 1, 1, 5, 0, 0, '+15')",
                "2019-12-31 14:00:00+00",
            ),
            // a zone name keeps the POSIX sign
            (
                "SELECT make_timestamptz(2020, 1, 1, 5, 0, 0, 'UTC+01')",
                "2020-01-01 06:00:00+00",
            ),
        ],
    );
    refusals(
        &mut s,
        &[
            (
                "SELECT make_timestamptz(2020, 1, 1, 5, 0, 0, '+16')",
                "22023",
                "numeric time zone \"+16\" out of range",
            ),
            (
                "SELECT make_timestamptz(2020, 1, 1, 5, 0, 0, '01')",
                "22023",
                "invalid input syntax for type numeric time zone: \"01\"",
            ),
        ],
    );
}

/// `sql` with one parameter of type `oid` bound in binary, the result asked for in binary: the
/// first column's bytes, or the error's SQLSTATE and message.
fn bound(
    s: &mut TcpStream,
    sql: &str,
    oid: u32,
    value: &[u8],
) -> Result<Vec<u8>, (String, String)> {
    let mut parse = format!("\0{sql}\0").into_bytes();
    parse.extend_from_slice(&1u16.to_be_bytes());
    parse.extend_from_slice(&oid.to_be_bytes());
    send_msg(s, b'P', &parse);
    let mut bind = b"\0\0".to_vec();
    for n in [1u16, 1, 1] {
        bind.extend_from_slice(&n.to_be_bytes());
    }
    bind.extend_from_slice(&i32::try_from(value.len()).unwrap().to_be_bytes());
    bind.extend_from_slice(value);
    bind.extend_from_slice(&1u16.to_be_bytes());
    bind.extend_from_slice(&1u16.to_be_bytes());
    send_msg(s, b'B', &bind);
    send_msg(s, b'E', &[0, 0, 0, 0, 0]);
    send_msg(s, b'S', &[]);
    let msgs: Vec<PgMessage> = read_until_ready(s);
    if let Some(e) = msgs.iter().find(|m| m.ty == b'E') {
        return Err((
            field(&e.body, b'C').unwrap_or_default(),
            field(&e.body, b'M').unwrap_or_default(),
        ));
    }
    let row = msgs.iter().find(|m| m.ty == b'D').expect("a row");
    let len = i32::from_be_bytes(row.body[2..6].try_into().unwrap());
    Ok(row.body[6..6 + usize::try_from(len).unwrap()].to_vec())
}

#[test]
fn binary_dates_and_timestamps_at_the_ends() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    let _guard = crate::common::ChildGuard(child);
    let out = |m: &str| Err(("22008".to_string(), m.to_string()));
    let date = |d: i32| d.to_be_bytes().to_vec();
    let ts = |t: i64| t.to_be_bytes().to_vec();
    // days and micros from 2000-01-01; the extremes are the infinities
    assert_eq!(
        bound(&mut s, "SELECT $1::date", 1082, &date(i32::MAX)),
        Ok(date(i32::MAX))
    );
    assert_eq!(
        bound(&mut s, "SELECT $1::date", 1082, &date(i32::MIN)),
        Ok(date(i32::MIN))
    );
    assert_eq!(
        bound(&mut s, "SELECT $1::date", 1082, &date(-2_451_545)),
        Ok(date(-2_451_545))
    );
    assert_eq!(
        bound(&mut s, "SELECT $1::date", 1082, &date(-2_451_546)),
        out("date out of range")
    );
    assert_eq!(
        bound(&mut s, "SELECT $1::date", 1082, &date(2_145_031_949)),
        out("date out of range")
    );
    for (oid, cast) in [
        (1114, "SELECT $1::timestamp"),
        (1184, "SELECT $1::timestamptz"),
    ] {
        for t in [i64::MAX, i64::MIN, -211_813_488_000_000_000] {
            assert_eq!(bound(&mut s, cast, oid, &ts(t)), Ok(ts(t)), "{oid} {t}");
        }
        assert_eq!(
            bound(&mut s, cast, oid, &ts(-211_813_488_000_000_001)),
            out("timestamp out of range"),
            "{oid}"
        );
    }
}

#[test]
fn values_at_the_ends_survive_a_restart() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    ok(&mut s, "SET TIME ZONE 'Asia/Tokyo'");
    ok(
        &mut s,
        "CREATE TABLE re (k int, t timestamp, z timestamptz, d date)",
    );
    ok(
        &mut s,
        "INSERT INTO re VALUES \
         (1, '4714-11-23 23:59:59.9999996 BC', '294247-01-09 03:00:54.775806+00'::timestamptz + interval '1 day', to_date('4714-11-24 BC', 'YYYY-MM-DD BC')), \
         (2, '294247-01-10 04:00:54.4'::timestamp(0), make_timestamptz(294247, 1, 10, 5, 0, 54.775806, '+01'), to_date('5874897-12-31', 'YYYY-MM-DD'))",
    );
    ok(&mut s, "BEGIN");
    ok(
        &mut s,
        "INSERT INTO re VALUES (3, date '294247-01-10' + time '04:00:54.775806', date '294247-01-10' + timetz '13:00:54.775806+09', make_date(-4714, 11, 24))",
    );
    ok(&mut s, "COMMIT");
    let child = crate::e2e_drop_column_920::across_restarts(&dir, child, |s| {
        ok(s, "SET TIME ZONE 'UTC'");
        assert_eq!(
            one(
                s,
                "SELECT string_agg(k || ' ' || t || ' ' || z::text || ' ' || d, ', ' ORDER BY k) FROM re"
            ),
            "1 4714-11-24 00:00:00 BC 294247-01-10 03:00:54.775806+00 4714-11-24 BC, \
             2 294247-01-10 04:00:54 294247-01-10 04:00:54.775806+00 5874897-12-31, \
             3 294247-01-10 04:00:54.775806 294247-01-10 04:00:54.775806+00 4714-11-24 BC"
        );
    });
    drop(crate::common::ChildGuard(child));
}
