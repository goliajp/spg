//! 9.2.0 — MySQL's HOUR, MINUTE, SECOND and MICROSECOND read a TIME, a
//! DATETIME, a DATE (midnight), and text or a number read as one of those, as
//! MySQL 9.7 does: `hour('2020-01-01 10:20:30')` is 10, `hour(102030)` 10,
//! `hour(30)` 0 (thirty seconds), and what is no time NULL. SPG refused a DATE
//! and a TIME column ("FUNCTION hour does not exist"), refused text with a date
//! ("invalid time"), and read a number as a date, so `hour(102030)` was NULL.

use crate::e2e_mysqlwire_query::{auth_open_mode_with_db, exec_ok, query_rows, spawn};

#[test]
fn the_time_parts_of_every_kind_of_value() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode_with_db(&addr, "hr");
    exec_ok(
        &mut s,
        "create table t (d date, dt datetime(6), tm time(6), ts timestamp(6) null)",
    );
    exec_ok(
        &mut s,
        "insert into t values ('2020-01-02', '2020-01-02 10:20:30.123456', '15:20:30.5', \
         '2020-01-02 10:20:30.25')",
    );
    for (sql, want) in [
        (
            "select hour(d), minute(d), second(d), microsecond(d) from t",
            "0 0 0 0",
        ),
        (
            "select hour(dt), minute(dt), second(dt), microsecond(dt) from t",
            "10 20 30 123456",
        ),
        (
            "select hour(tm), minute(tm), second(tm), microsecond(tm) from t",
            "15 20 30 500000",
        ),
        (
            "select hour(ts), minute(ts), second(ts), microsecond(ts) from t",
            "10 20 30 250000",
        ),
        (
            "select hour('2020-01-01 10:20:30'), minute('2020-01-01 10:20:30'), \
             second('2020-01-01 10:20:30.5'), microsecond('2020-01-01 10:20:30.5')",
            "10 20 30 500000",
        ),
        (
            "select hour('10:20:30'), hour('2020-01-01'), hour('abc'), \
             microsecond('10:20:30.000123'), hour('-10:20:30'), minute('10:20'), \
             hour(' 10:20:30'), hour(true), microsecond(10.5), hour(-102030)",
            "10 0 NULL 123 10 20 10 0 500000 10",
        ),
        (
            "select hour(20200102102030), hour(102030), minute(1020), hour(30), second(30), \
             hour(20200102), hour(1234567), hour(10.5), hour('10'), hour('2020-13-01 10:00:00')",
            "10 10 10 0 30 NULL NULL 0 0 NULL",
        ),
        (
            "select second(-1.5), microsecond(-1.5), microsecond(-102030.25), \
             minute(' 2020-01-01 10:20:30 '), second(' 30 ')",
            "1 500000 250000 20 30",
        ),
    ] {
        let row: Vec<String> = query_rows(&mut s, sql)[0]
            .iter()
            .map(|v| v.clone().unwrap_or_else(|| "NULL".into()))
            .collect();
        assert_eq!(row.join(" "), want, "{sql}");
    }
}
