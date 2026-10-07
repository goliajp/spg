//! 9.2.0 — a timestamptz argument is read in the session's zone by
//! `date_trunc`, `date_bin`, `date_part`, `age`, `to_char`, `format` and
//! `concat`, in a WHERE clause as in the select list, and an untyped
//! literal beside one is a timestamptz. A WHERE compiled these calls
//! without the session, so `WHERE date_trunc('day', t) = …` matched no
//! row in Pacific/Kiritimati; `date_part` took its fields from UTC; `age`
//! counted in UTC across a DST change. Expected values are PostgreSQL
//! 18.6's.

use crate::e2e_drop_column_920::{one, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

#[test]
fn timestamptz_calls_read_the_session_zone() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    ok(&mut s, "SET TIME ZONE 'Pacific/Kiritimati'");
    ok(&mut s, "CREATE TABLE sz (t timestamptz, n timestamp)");
    ok(
        &mut s,
        "INSERT INTO sz VALUES ('2026-10-08 00:00+14', '2026-10-08 00:00')",
    );
    assert_eq!(
        one(
            &mut s,
            "SELECT date_trunc('day', t), date_bin('1 day', t, '2026-01-01'), date_part('hour', t), \
             to_char(t, 'YYYY-MM-DD HH24 TZH'), age(t, '2026-01-01'), format('%s', t) FROM sz"
        ),
        "2026-10-08 00:00:00+14|2026-10-08 00:00:00+14|0|2026-10-08 00 +14|9 mons 7 days|\
         2026-10-08 00:00:00+14"
    );
    for cond in [
        "t = date_trunc('day', '2026-10-08 05:00+14'::timestamptz)",
        "t = date_trunc('day', t)",
        "date_trunc('day', t) = '2026-10-08 00:00+14'",
        "date_bin('1 day', t, '2026-01-01') = '2026-10-08 00:00+14'",
        "date_part('hour', t) = 0",
        "to_char(t, 'YYYY-MM-DD HH24 TZH') = '2026-10-08 00 +14'",
        "format('%s', t) = '2026-10-08 00:00:00+14'",
        "age(t, '2026-01-01') = age(t, '2026-01-01')",
        "date_trunc('day', n) = '2026-10-08 00:00'",
    ] {
        assert_eq!(
            one(&mut s, &format!("SELECT count(*) FROM sz WHERE {cond}")),
            "1",
            "{cond}"
        );
    }
    assert_eq!(
        one(
            &mut s,
            "SELECT date_part('day', '2026-10-08 00:00+14'::timestamptz), \
             date_part('timezone_hour', '2026-10-08 00:00+14'::timestamptz)"
        ),
        "8|14"
    );
    ok(&mut s, "SET TIME ZONE 'America/New_York'");
    ok(&mut s, "CREATE TABLE ny (t timestamptz, o timestamptz)");
    ok(
        &mut s,
        "INSERT INTO ny VALUES ('2024-03-10 12:00-04', '2024-01-01 00:00-05')",
    );
    assert_eq!(
        one(
            &mut s,
            "SELECT date_trunc('day', t), date_bin('1 day', t, o), date_bin('6 hours', t, '2024-03-10'), \
             date_part('epoch', t), date_part('timezone_hour', t), age(t, o), age(t, '2024-03-09') FROM ny"
        ),
        "2024-03-10 00:00:00-05|2024-03-10 00:00:00-05|2024-03-10 07:00:00-04|1710086400|-4|\
         2 mons 9 days 12:00:00|1 day 12:00:00"
    );
    assert_eq!(
        one(
            &mut s,
            "SELECT age('2024-03-11 00:00-04'::timestamptz, '2024-03-10 00:00-05'::timestamptz)"
        ),
        "1 day"
    );
    assert_eq!(
        one(
            &mut s,
            "SELECT count(*) FROM ny WHERE age(t, '2024-03-09') = '1 day 12:00:00' \
             AND concat(t, '') = '2024-03-10 12:00:00-04' AND date_part('timezone_hour', t) = -4"
        ),
        "1"
    );
    let _ = child.kill();
    let _ = child.wait();
}
