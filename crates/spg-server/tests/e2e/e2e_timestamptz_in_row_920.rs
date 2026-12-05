//! 9.2.0 — a timestamptz inside a record prints in the session's zone with
//! its offset. A record's fields carry no column type, so a row value, a
//! whole-row reference, a composite-typed value or column and an array of
//! rows all printed a timestamptz field as the UTC clock with no offset,
//! and `SET timezone` changed nothing. Expected values are PostgreSQL
//! 18.6's for the same statements; the stored composite column is read
//! again after a kill, and after a checkpoint and another kill.

use crate::e2e_drop_column_920::{across_restarts, start};
use crate::e2e_table_locks_920::{ok, unique_dir};
use std::net::TcpStream;

fn rows(s: &mut TcpStream, sql: &str) -> String {
    ok(s, sql).join(";")
}

fn check(s: &mut TcpStream) {
    ok(s, "SET timezone = 'Asia/Tokyo'");
    for (sql, want) in [
        (
            "SELECT row(t, n) FROM tz ORDER BY n",
            r#"("2020-07-01 21:00:00+09",1);("2020-07-01 20:00:00+09",2);(,3)"#,
        ),
        (
            "SELECT tz FROM tz ORDER BY n",
            r#"("2020-07-01 21:00:00+09",1);("2020-07-01 20:00:00+09",2);(,3)"#,
        ),
        (
            "SELECT row(t, n)::text || '!' FROM tz WHERE n = 1",
            r#"("2020-07-01 21:00:00+09",1)!"#,
        ),
        (
            "SELECT array[row(t, n)] FROM tz WHERE n = 1",
            r#"{"(\"2020-07-01 21:00:00+09\",1)"}"#,
        ),
        (
            "SELECT row(row(t), n) FROM tz WHERE n = 1",
            r#"("(""2020-07-01 21:00:00+09"")",1)"#,
        ),
        (
            "SELECT row('2020-01-01 00:00:00+00', '2020-01-01 00:00:00')::ct",
            r#"("2020-01-01 09:00:00+09","2020-01-01 00:00:00")"#,
        ),
        (
            "SELECT id, c FROM cc ORDER BY id",
            r#"1|("2020-01-01 09:00:00+09","2020-01-01 00:00:00");2|("2020-01-01 09:00:00+09","2020-01-01 00:00:00");3|(,"2020-01-01 00:00:00")"#,
        ),
        (
            "SELECT (c).t, (c).t + interval '1 hour' FROM cc WHERE id = 1",
            "2020-01-01 09:00:00+09|2020-01-01 10:00:00+09",
        ),
        (
            "SELECT (row(t, n)).f1, pg_typeof((row(t, n)).f1) FROM tz WHERE n = 1",
            "2020-07-01 21:00:00+09|timestamp with time zone",
        ),
        (
            "SELECT row(array[t]) FROM tz WHERE n = 1",
            r#"("{""2020-07-01 21:00:00+09""}")"#,
        ),
        ("SELECT (row(t, n)).f1 = t FROM tz ORDER BY n", "t;t;NULL"),
        (
            "SELECT row(t, n) = row('2020-07-01 21:00:00+09'::timestamptz, 1) FROM tz ORDER BY n",
            "t;f;f",
        ),
        (
            "SELECT row(t) < row('2020-07-01 11:30:00+00'::timestamptz) FROM tz ORDER BY n",
            "f;t;NULL",
        ),
        ("SELECT n FROM tz ORDER BY row(t), n", "2;1;3"),
        (
            "SELECT a.n, b.n FROM tz a JOIN tz b ON row(a.t) = row(b.t) ORDER BY 1, 2",
            "1|1;2|2",
        ),
        (
            "SELECT c, count(*) FROM cc GROUP BY c ORDER BY 1",
            r#"("2020-01-01 09:00:00+09","2020-01-01 00:00:00")|2;(,"2020-01-01 00:00:00")|1"#,
        ),
        (
            "SELECT id FROM cc WHERE c = row('2020-01-01 00:00:00+00', '2020-01-01 00:00:00')::ct ORDER BY id",
            "1;2",
        ),
        (
            "SELECT row_to_json(row(t, n)) FROM tz WHERE n = 1",
            r#"{"f1":"2020-07-01T21:00:00+09:00","f2":1}"#,
        ),
    ] {
        assert_eq!(rows(s, sql), want, "{sql}");
    }
    ok(s, "SET timezone = 'America/New_York'");
    assert_eq!(
        rows(s, "SELECT c FROM cc WHERE id = 1"),
        r#"("2019-12-31 19:00:00-05","2020-01-01 00:00:00")"#
    );
    assert_eq!(
        rows(s, "SELECT tz FROM tz WHERE n = 1"),
        r#"("2020-07-01 08:00:00-04",1)"#
    );
    ok(s, "SET timezone = 'UTC'");
    assert_eq!(
        rows(s, "SELECT c FROM cc WHERE id = 1"),
        r#"("2020-01-01 00:00:00+00","2020-01-01 00:00:00")"#
    );
    assert_eq!(
        rows(s, "SELECT row('2020-01-01 00:00:00+00'::timestamptz)"),
        r#"("2020-01-01 00:00:00+00")"#
    );
}

#[test]
fn a_timestamptz_in_a_row_prints_in_the_session_zone() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    for sql in [
        "CREATE TABLE tz (t timestamptz, n int)",
        "INSERT INTO tz VALUES ('2020-07-01 12:00:00+00', 1), ('2020-07-01 13:00:00+02', 2), (NULL, 3)",
        "CREATE TYPE ct AS (t timestamptz, d timestamp)",
        "CREATE TABLE cc (id int, c ct)",
        "INSERT INTO cc VALUES (1, row('2020-01-01 00:00:00+00', '2020-01-01 00:00:00')), \
         (2, row('2020-01-01 09:00:00+09', '2020-01-01 00:00:00')), \
         (3, row(NULL, '2020-01-01 00:00:00'))",
    ] {
        ok(&mut s, sql);
    }
    drop(s);
    let mut child = across_restarts(&dir, child, check);
    let _ = child.kill();
    let _ = child.wait();
}
