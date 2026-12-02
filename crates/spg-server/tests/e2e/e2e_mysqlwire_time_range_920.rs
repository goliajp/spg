//! 9.2.0 — a MySQL TIME is a signed duration from -838:59:59 to
//! 838:59:59, as MySQL 9.7 stores it: `'35:20:30'`, `'-1:02:03.25'`,
//! `'3 10:00:00'` and `102030` all fit a TIME column, a value past the
//! range is refused in strict mode (1292) and clamped with a warning
//! otherwise. SPG held a TIME to a time of day and refused all of these.
//! A date, datetime or time in arithmetic, or beside a number, is the
//! number its digits spell (`DATE '2020-01-02' + 0` is 20200102), and
//! CURTIME, SEC_TO_TIME, MAKETIME and TIMEDIFF answer a TIME, not text.
//! Those functions and ADDTIME / SUBTIME read numbers and text as MySQL
//! does: a fraction is kept, an integer below eight digits is a TIME, and
//! what is no time is NULL with warning 1292 where SPG raised.

use crate::e2e_mysqlwire_column_meta_920::defs;
use crate::e2e_mysqlwire_query::{auth_open_mode_with_db, err_of, exec_ok, query_rows, spawn};

fn rows(s: &mut std::net::TcpStream, sql: &str) -> Vec<Vec<String>> {
    query_rows(s, sql)
        .into_iter()
        .map(|r| {
            r.into_iter()
                .map(|v| v.unwrap_or_else(|| "NULL".into()))
                .collect()
        })
        .collect()
}

#[test]
fn a_time_column_holds_a_duration() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode_with_db(&addr, "tr");
    exec_ok(&mut s, "create table t (id int, tm time, t3 time(3))");
    exec_ok(&mut s, "insert into t values (1, '35:20:30', '35:20:30.5')");
    exec_ok(
        &mut s,
        "insert into t values (2, '-10:00:00', '-1:02:03.25')",
    );
    exec_ok(&mut s, "insert into t values (3, '3 10:00:00', 102030)");
    exec_ok(&mut s, "insert into t values (4, '838:59:59', 1020)");
    assert_eq!(
        rows(
            &mut s,
            "select tm, t3, hour(tm), time_to_sec(tm), tm + 0, tm > '24:00:00' from t order by id"
        ),
        [
            ["35:20:30", "35:20:30.500", "35", "127230", "352030", "1"],
            ["-10:00:00", "-01:02:03.250", "10", "-36000", "-100000", "0"],
            ["82:00:00", "10:20:30.000", "82", "295200", "820000", "1"],
            [
                "838:59:59",
                "00:10:20.000",
                "838",
                "3020399",
                "8385959",
                "1"
            ],
        ]
    );
    let refused = err_of(&mut s, "insert into t values (5, '839:00:00', null)");
    assert_eq!(
        (refused.0, refused.2.as_str()),
        (
            1292,
            "Incorrect time value: '839:00:00' for column 'tm' at row 1"
        )
    );
    let refused = err_of(&mut s, "insert into t values (5, '10:70:00', null)");
    assert_eq!(refused.0, 1292);
    exec_ok(
        &mut s,
        "insert ignore into t values (6, '-900:00:00', null), (7, 'abc', null), (8, '12:30:45x', null)",
    );
    assert_eq!(
        rows(&mut s, "show warnings"),
        [
            [
                "Warning",
                "1264",
                "Out of range value for column 'tm' at row 1"
            ],
            ["Warning", "1265", "Data truncated for column 'tm' at row 2"],
            ["Warning", "1265", "Data truncated for column 'tm' at row 3"],
        ]
    );
    exec_ok(&mut s, "update t set tm = '-500:00:00' where id = 7");
    assert_eq!(
        rows(&mut s, "select tm from t where id > 5 order by id"),
        [["-838:59:59"], ["-500:00:00"], ["12:30:45"]]
    );
}

#[test]
fn time_reads_and_clamps_as_mysql_does() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode_with_db(&addr, "tc");
    assert_eq!(
        rows(
            &mut s,
            "select time('35 1:00:00'), time('abc'), time(-102030), time(8395959), \
             time('8395959'), cast('10:00:00.5' as time), time(-0.5)"
        ),
        [[
            "838:59:59",
            "NULL",
            "-10:20:30",
            "NULL",
            "838:59:59",
            "10:00:01",
            "-00:00:00.5"
        ]]
    );
    assert_eq!(
        rows(&mut s, "show warnings")
            .into_iter()
            .map(|w| w[2].clone())
            .collect::<Vec<_>>(),
        [
            "Truncated incorrect time value: '35 1:00:00'",
            "Truncated incorrect time value: 'abc'",
            "Truncated incorrect time value: '8395959'",
            "Truncated incorrect time value: '8395959'",
        ]
    );
    assert_eq!(
        rows(
            &mut s,
            "select sec_to_time(4000000), maketime(900, 0, 0), \
             timediff('-800:00:00', '800:00:00'), addtime('800:00:00', '100:00:00')"
        ),
        [["838:59:59", "838:59:59", "-838:59:59", "838:59:59"]]
    );
    assert_eq!(
        rows(&mut s, "show warnings")[3][1..],
        [
            "6527",
            "TIME value is out of range in 'addtime('800:00:00','100:00:00')'"
        ]
    );
    assert_eq!(
        rows(
            &mut s,
            "select date('2020-01-02') + 0, date('2020-03-01') - date('2020-02-28'), \
             time('10:00:00') - time('01:00:00'), time('1:00:00.25') + 0, \
             date('2020-01-02') = 20200102, date('2020-01-02') + interval 1 day"
        ),
        [["20200102", "73", "90000", "10000.25", "1", "2020-01-03"]]
    );
}

#[test]
fn the_clock_and_time_functions_answer_a_time() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode_with_db(&addr, "tf");
    assert_eq!(
        rows(
            &mut s,
            "select now() > 0, curdate() > 20200101, \
             curtime() + 0 = hour(curtime()) * 10000 + minute(curtime()) * 100 + second(curtime()), \
             sec_to_time(5) + 0, maketime(1, 2, 3) + 0, timediff('1:00', '0:30') + 0"
        ),
        [["1", "1", "1", "5", "10203", "3000"]]
    );
    let shown: Vec<(u8, u32, u8)> = defs(
        &mut s,
        "select curtime(), curtime(3), sec_to_time(5), maketime(1, 2, 3), timediff('1:00', '0:30')",
    )
    .into_iter()
    .map(|(_, _, len, ty, _, dec)| (ty, len, dec))
    .collect();
    assert_eq!(
        shown,
        [
            (11, 8, 0),
            (11, 12, 3),
            (11, 10, 0),
            (11, 10, 0),
            (11, 10, 0)
        ]
    );
}

#[test]
fn time_functions_read_numbers_and_text() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode_with_db(&addr, "ta");
    assert_eq!(
        rows(
            &mut s,
            "select timediff('1:00', 30), addtime(10000, '0:30'), addtime('1:00', 1.5), \
             addtime(20200101, '0:30'), addtime('2020-01-01 00:00:00', 30), timediff(-30, 30)"
        ),
        [[
            "00:59:30",
            "01:30:00",
            "01:00:01.500000",
            "2020-01-01 00:30:00",
            "2020-01-01 00:00:30",
            "-00:01:00"
        ]]
    );
    assert_eq!(
        rows(
            &mut s,
            "select addtime('abc', '1:00'), subtime('1:00', 'abc')"
        ),
        [["NULL", "NULL"]]
    );
    assert_eq!(
        rows(&mut s, "show warnings"),
        [
            ["Warning", "1292", "Incorrect datetime value: 'abc'"],
            ["Warning", "1292", "Truncated incorrect time value: 'abc'"],
        ]
    );
    assert_eq!(
        rows(
            &mut s,
            "select sec_to_time(1.5), sec_to_time(-1.25), sec_to_time(1.5) + 0, maketime(1, 2, 3.25), \
             maketime(1.4, 2, 3), maketime(-1.5, 2, 3), maketime(1, 2, 60), time_to_sec(maketime(1, 2, 59.9999999))"
        ),
        [[
            "00:00:01.5",
            "-00:00:01.25",
            "1.5",
            "01:02:03.25",
            "01:02:03",
            "-02:02:03",
            "NULL",
            "3780"
        ]]
    );
    rows(&mut s, "select sec_to_time('abc')");
    assert_eq!(
        rows(&mut s, "show warnings"),
        [[
            "Warning",
            "1292",
            "Truncated incorrect DECIMAL value: 'abc'"
        ]]
    );
}
