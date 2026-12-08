//! A log the published 9.1.0 server wrote replays to what 9.1.0 committed
//! where this release reads the same statement otherwise: fractional
//! seconds past the microsecond, a key naming a column twice, and a
//! child column that differs from an added one only in precision. The
//! fixture is the log 9.1.0 left when killed after these statements,
//! before any checkpoint:
//!
//! ```text
//!   CREATE TABLE f (k int, ts timestamp, tz timestamptz, t6 timestamp(6), d date)
//!   INSERT INTO f VALUES (1, '2020-01-01 00:00:00.1234567',
//!       '2020-01-01 00:00:00.9999999+00', '2020-01-01 00:00:00.1234565',
//!       '2020-12-31 23:59:59.9999995')
//!   INSERT INTO f VALUES (2, '2020-12-31 23:59:59.9999995',
//!       '2020-12-31 23:59:59.123456789+00', NULL, NULL)
//!   CREATE TABLE u (a int, b int)
//!   ALTER TABLE u ADD UNIQUE (a, a)
//!   INSERT INTO u VALUES (1, 1), (2, 2)
//!   CREATE TABLE hp (a int)
//!   CREATE TABLE hc (a int, c time(3))
//!   ALTER TABLE hc INHERIT hp
//!   ALTER TABLE hp ADD COLUMN c time(4)
//!   INSERT INTO hc VALUES (1, '10:00:00.12345')
//!   INSERT INTO hp VALUES (2, '10:00:00.12345')
//!   CREATE TABLE ip (a int)
//!   CREATE TABLE ic (b int) INHERITS (ip)
//!   ALTER TABLE ip ADD COLUMN IF NOT EXISTS a int
//!   ALTER TABLE ip DROP COLUMN a
//!   INSERT INTO ic VALUES (7, 8)
//!   CREATE TABLE fd (k int, d date)
//!   INSERT INTO fd VALUES (1, '2020-01-01 23:00-05'), (2, '2020-01-01 01:00+05')
//!   CREATE TABLE xi (k int, ts timestamp, tz timestamptz, d date)
//!   INSERT INTO xi VALUES (1, '294247-01-10 04:00:54.775807',
//!       '294247-01-10 04:00:54.775807+00', '294247-01-10 04:00:54.775807')
//!   INSERT INTO xi (k, ts, tz) VALUES (2, date '294247-01-10' + time '04:00:54.775807',
//!       timestamp '294247-01-10 04:00:54.775806' + interval '1 microsecond')
//! ```
//!
//! and, in a MySQL session:
//!
//! ```text
//!   create table m (k int, a datetime(6), b datetime(0))
//!   insert into m values (1, '2020-01-01 00:00:00.1234567', '2020-01-01 00:00:00.4999995')
//!   insert into m values (2, '2020-01-01 00:00:00.1234565', '2020-01-01 00:00:00.5')
//! ```
//!
//! 9.1.0 kept the first six digits, built the key, merged the child's
//! column, kept `ic.a` and stored the day of the zoned instant in UTC
//! (2020-01-02, 2019-12-31); PostgreSQL 18.6, and this release, round to
//! the microsecond, refuse the other two and keep the day as written. A
//! finite timestamp landing on the i64 extreme was stored as infinity (and
//! the date as 294247-01-10); this release refuses it.

use std::path::Path;

use crate::e2e_comments_920::copy_dir;
use crate::e2e_drop_column_920::{err, one, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

const F: &str = "SELECT string_agg(concat_ws('|', k, ts, tz AT TIME ZONE 'UTC', t6, d), ',' \
                 ORDER BY k) FROM f";
const FD: &str = "SELECT string_agg(k || '|' || d, ',' ORDER BY k) FROM fd";

#[test]
fn an_older_release_log_replays_its_fractions_and_keys_as_committed() {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../xtests/upgrade-fixtures/replay-resolution/910-wal-fraction-precision");
    let dir = unique_dir();
    copy_dir(&fixture, &dir);
    let (mut child, mut s) = start(&dir);
    // what 9.1.0 answered before it was killed
    let f = "1|2020-01-01 00:00:00.123456|2020-01-01 00:00:00.999999|\
             2020-01-01 00:00:00.123456|2020-12-31,\
             2|2020-12-31 23:59:59.999999|2020-12-31 23:59:59.123456";
    assert_eq!(one(&mut s, F), f);
    assert_eq!(
        one(
            &mut s,
            "SELECT string_agg(a || ':' || b, ',' ORDER BY a) FROM u"
        ),
        "1:1,2:2"
    );
    assert_eq!(
        one(
            &mut s,
            "SELECT count(*) FROM pg_constraint WHERE conrelid = 'u'::regclass AND contype = 'u'"
        ),
        "1"
    );
    assert_eq!(
        one(&mut s, "SELECT string_agg(a::text, ',' ORDER BY a) FROM hp"),
        "1,2"
    );
    assert_eq!(one(&mut s, "SELECT a || ':' || b FROM ic"), "7:8");
    assert_eq!(one(&mut s, FD), "1|2020-01-02,2|2019-12-31");
    assert_eq!(
        one(
            &mut s,
            "SELECT string_agg(concat_ws('|', k, ts, tz, d), ',' ORDER BY k) FROM xi"
        ),
        "1|infinity|infinity|294247-01-10,2|infinity|infinity"
    );
    assert_eq!(
        one(
            &mut s,
            "SELECT string_agg(k || '|' || a, ',' ORDER BY k) FROM m"
        ),
        "1|2020-01-01 00:00:00.123456,2|2020-01-01 00:00:00.123456"
    );
    // what this release writes runs by its own rule, after a crash too
    ok(
        &mut s,
        "INSERT INTO f (k, ts) VALUES (3, '2020-01-01 00:00:00.1234567')",
    );
    assert!(err(&mut s, "ALTER TABLE u ADD UNIQUE (b, b)").starts_with("42701 "));
    ok(&mut s, "INSERT INTO fd VALUES (3, '2020-01-01 23:00-05')");
    child.kill().unwrap();
    child.wait().unwrap();
    let (mut child, mut s) = start(&dir);
    assert_eq!(one(&mut s, F), format!("{f},3|2020-01-01 00:00:00.123457"));
    assert_eq!(one(&mut s, FD), "1|2020-01-02,2|2019-12-31,3|2020-01-01");
    child.kill().unwrap();
    child.wait().unwrap();
}
