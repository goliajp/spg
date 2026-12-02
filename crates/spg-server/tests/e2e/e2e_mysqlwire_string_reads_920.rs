//! 9.2.0 — strings in MySQL 9.7's date functions and collation-aware
//! string functions. SPG refused `year('2020-03-04 05:06:07')` and
//! `datediff()` of datetimes as invalid dates, where MySQL takes the date;
//! and compared `strcmp('a', 'A')`, `instr('ab', 'B')` and `nullif('a',
//! 'A')` byte for byte.

use std::net::TcpStream;

use crate::e2e_mysqlwire_query::{auth_open_mode_with_db, err_of, exec_ok, query_rows, spawn};

/// Each select list beside MySQL's answer, the warnings after it.
fn check(s: &mut TcpStream, from: &str, cases: &[(&str, &str)]) {
    for (expr, want) in cases {
        let mut got = query_rows(s, &format!("select {expr}{from}"))
            .into_iter()
            .flatten()
            .map(|v| v.unwrap_or_else(|| "NULL".into()))
            .collect::<Vec<_>>()
            .join(",");
        for w in query_rows(s, "show warnings") {
            got = format!("{got} !{}", w[2].clone().unwrap());
        }
        assert_eq!(&got, want, "{expr}");
    }
}

#[test]
fn a_date_function_takes_the_date_of_a_string() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode_with_db(&addr, "dr");
    exec_ok(
        &mut s,
        "create table t (s varchar(30), w varbinary(30), y int)",
    );
    exec_ok(
        &mut s,
        "insert into t values ('2020-03-04 05:06:07', '2020-03-04 05:06:07', 0)",
    );
    check(
        &mut s,
        " from t",
        &[
            (
                "year(s), month(s), day(s), dayofmonth(s), dayofweek(s), dayofyear(s)",
                "2020,3,4,4,4,64",
            ),
            (
                "quarter(s), week(s), weekday(s), weekofyear(s), yearweek(s)",
                "1,9,2,10,202009",
            ),
            (
                "dayname(s), monthname(s), last_day(s), to_days(s)",
                "Wednesday,March,2020-03-31,737853",
            ),
            (
                "to_seconds(s), datediff(s, '2020-03-01 23:59:59')",
                "63750517567,3",
            ),
            (
                "year(w), last_day(w), hour(w), datediff(w, w)",
                "2020,2020-03-31,5,0",
            ),
            (
                "s + interval 1 day, interval 1 day + w, w - interval 1 day",
                "2020-03-05 05:06:07,2020-03-05 05:06:07,2020-03-03 05:06:07",
            ),
            ("extract(day from w), extract(hour from s)", "4,5"),
        ],
    );
    check(
        &mut s,
        "",
        &[
            (
                "year('20200304'), year('200304'), year('20-3-4'), year('75-3-4')",
                "2020,2020,2020,1975",
            ),
            (
                "day('2020-03-4'), day('2020-03-04T05:06:07'), day('20200304050607'), day('2020-3-4 5')",
                "4,4,4,4",
            ),
            (
                "month('2020-00-00'), day('2020-00-05'), quarter('2020-00-00')",
                "0,5,0",
            ),
            (
                "year('abc'), last_day(''), day('2020-13-01'), day('2021-02-29')",
                "NULL,NULL,NULL,NULL !Truncated incorrect date value: 'abc' \
                 !Truncated incorrect date value: '' !Truncated incorrect date value: '2020-13-01' \
                 !Truncated incorrect date value: '2021-02-29'",
            ),
            (
                "day('2020-03-04x'), day('2020-03-04 25:00:00')",
                "4,NULL !Truncated incorrect date value: '2020-03-04x' \
                 !Truncated incorrect date value: '2020-03-04 25:00:00'",
            ),
            (
                "year('0000-00-00'), dayofweek('2020-00-05')",
                "NULL,NULL !Truncated incorrect date value: '0000-00-00' \
                 !Truncated incorrect date value: '2020-00-05'",
            ),
            (
                "'x' + interval 1 day, date_add('x', interval 1 day), date_format('x', '%Y')",
                "NULL,NULL,NULL !Incorrect datetime value: 'x' !Incorrect datetime value: 'x' \
                 !Incorrect datetime value: 'x'",
            ),
            (
                "'2020-03-04' + interval 1 day, '2020-3-4 5:6' + interval 1 hour",
                "2020-03-05,2020-03-04 06:06:00",
            ),
            (
                "convert_tz('x', '+00:00', '+01:00'), timestampdiff(day, '2020-1-1', '2020-01-03 12:00:00')",
                "NULL,2 !Incorrect datetime value: 'x'",
            ),
            (
                "timestampadd(day, 1, date'2020-01-01'), timestampadd(hour, 1, date'2020-01-01')",
                "2020-01-02,2020-01-01 01:00:00",
            ),
            (
                "timestampadd(month, 1, '2020-01-31'), timestampadd(minute, 1, '2020-01-31')",
                "2020-02-29,2020-01-31 00:01:00",
            ),
            (
                "hour('x'), time_to_sec('y'), time_to_sec('-1:00:00'), time_to_sec('2020-03-04 00:00:09')",
                "NULL,NULL,-3600,9 !Truncated incorrect time value: 'x' !Truncated incorrect time value: 'y'",
            ),
            (
                "extract(hour from '05:06:07'), extract(hour from '30:00:00'), extract(hour from '2020-03-04')",
                "5,30,0",
            ),
            (
                "extract(microsecond from '05:06:07.5'), extract(hour_minute from '05:06:07')",
                "500000,506",
            ),
            (
                "extract(hour_second from time'05:06:07'), extract(hour from time'-05:06:07'), \
                 extract(minute_second from '05:06:07'), extract(second_microsecond from '05:06:07.5')",
                "50607,-5,607,7500000",
            ),
            (
                "extract(hour_microsecond from '01:02:03.5'), extract(minute_microsecond from '01:02:03.5')",
                "10203500000,203500000",
            ),
            (
                "extract(day_hour from '2020-03-04 05:06:07'), extract(year_month from '2020-03-04')",
                "405,202003",
            ),
            (
                "extract(week from '2020-03-04'), extract(week from date'2021-01-03')",
                "9,1",
            ),
            (
                "extract(day from 'x'), extract(minute from 'x')",
                "NULL,NULL !Incorrect datetime value: 'x' !Truncated incorrect time value: 'x'",
            ),
        ],
    );
    for (sql, want) in [
        (
            "update t set y = year('x')",
            "Truncated incorrect date value: 'x'",
        ),
        (
            "update t set y = hour('x')",
            "Truncated incorrect time value: 'x'",
        ),
        (
            "update t set y = extract(year from 'x')",
            "Incorrect datetime value: 'x'",
        ),
    ] {
        assert_eq!(
            err_of(&mut s, sql),
            (1292, "22007".into(), want.into()),
            "{sql}"
        );
    }
}

#[test]
fn string_functions_compare_by_collation() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode_with_db(&addr, "cf");
    exec_ok(
        &mut s,
        "create table t (s varchar(20), b varchar(20) collate utf8mb4_bin, \
         g varchar(20) collate utf8mb4_general_ci, n int, d date, w varbinary(20))",
    );
    exec_ok(
        &mut s,
        "insert into t values ('aBcÉ', 'aBcÉ', 'aBcÉ', 12, '2020-01-02', 'aBc')",
    );
    check(
        &mut s,
        " from t",
        &[
            (
                "instr('ab', 'B'), locate('B', 'ab'), position('B' in 'ab'), locate('B', 'abab', 3)",
                "2,2,2,4",
            ),
            (
                "instr('é', 'E'), instr('straße', 'SS'), instr('ßa', 'a'), instr('ab', '')",
                "1,5,2,1",
            ),
            (
                "instr(s, 'b'), instr(b, 'b'), instr(w, 'b'), instr(g, 'E'), locate('c', b)",
                "2,0,0,4,3",
            ),
            (
                "locate('', 'abc', 3), locate('c', 'abc', 0), locate('c', 'abc', -1), locate(null, 'a')",
                "3,0,0,NULL",
            ),
            ("instr(n, 2), instr(d, '-'), locate('b', s, 3)", "2,5,0"),
            (
                "strcmp('a', 'A'), strcmp('a', 'B'), strcmp('B', 'a'), strcmp('é', 'z'), strcmp('a ', 'a')",
                "0,-1,1,-1,1",
            ),
            (
                "strcmp(s, 'ABCÉ'), strcmp(b, 'ABCÉ'), strcmp(1, 2), strcmp(n, 12), strcmp(null, 'a')",
                "0,1,-1,0,NULL",
            ),
            ("strcmp(d, '2020-01-02'), strcmp(g, 'abce ')", "0,0"),
            (
                "field('B', 'a', 'b'), field(s, 'x', 'ABCÉ'), field(b, 'ABCÉ'), field('a', null, 'A')",
                "2,2,0,2",
            ),
            (
                "field('2', '02', 2), field(n, 1, 12), field(null, null)",
                "1,2,0",
            ),
            (
                "find_in_set('B', 'a,b'), find_in_set(s, 'x,ABCÉ'), find_in_set(b, 'x,ABCÉ'), find_in_set(2, '1,2'), find_in_set('a', '')",
                "2,2,0,2,0",
            ),
            (
                "nullif('a', 'A'), nullif(s, 'ABCÉ'), nullif(b, 'ABCÉ'), nullif(s, null), nullif(null, 1)",
                "NULL,NULL,aBcÉ,aBcÉ,NULL",
            ),
            (
                "nullif(n, '12'), nullif(n, 12.5), nullif(d, '2020-01-02'), nullif(n, 12)",
                "NULL,12,NULL,NULL",
            ),
        ],
    );
    let found = query_rows(
        &mut s,
        "select n from t where instr(s, 'bc') and position('BC' in s) = 2 \
         and nullif(s, 'zz') is not null and strcmp(s, 'abce') = 0",
    );
    assert_eq!(found, [[Some("12".to_string())]]);
}
