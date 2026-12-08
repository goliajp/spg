//! 9.2.0 — MySQL reads a DATETIME or TIME string with more than six
//! fractional digits by rounding to the microsecond, half up, and then to
//! the column's precision, so `.4999995` into DATETIME(0) is the next
//! second; a point with no digits is a zero fraction. Expected values are
//! MySQL 9.7.4's.

use crate::e2e_mysqlwire_query::{auth_open_mode, exec_ok, query_rows, spawn};

fn row(s: &mut std::net::TcpStream, sql: &str) -> Vec<String> {
    let rows = query_rows(s, sql);
    assert_eq!(rows.len(), 1, "{sql}");
    rows[0]
        .iter()
        .map(|c| c.clone().unwrap_or_else(|| String::from("NULL")))
        .collect()
}

#[test]
fn mysql_rounds_a_seventh_digit_half_up_then_to_the_column() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode(&addr);
    exec_ok(
        &mut s,
        "create table m (k int, a datetime(0), b datetime(6), c datetime(3), d time(0), \
         e time(6), g time(3))",
    );
    for values in [
        "(1, '2020-01-01 00:00:00.4999995', '2020-01-01 00:00:00.1234565', \
         '2020-01-01 00:00:00.1234995', '10:00:00.4999995', '10:00:00.1234565', \
         '10:00:00.1234995')",
        "(2, '2020-01-01 00:00:00.5', '2020-01-01 00:00:00.1234575', '2020-01-01 00:00:00.9995', \
         '10:00:00.5', '10:00:00.1234575', '10:00:00.9995')",
        "(3, '2020-01-01 00:00:00.9999995', '2020-01-01 23:59:59.9999995', \
         '2020-01-01 00:00:00.12345678901', '10:00:00.9999995', '23:59:59.9999995', \
         '10:00:00.12345678901')",
        "(4, '2020-01-01 00:00:00.', '2020-01-01 00:00:00.', null, '10:00:00.', '10:00:00.', null)",
    ] {
        exec_ok(&mut s, &format!("insert into m values {values}"));
    }
    let expected = [
        "1|2020-01-01 00:00:01|2020-01-01 00:00:00.123457|2020-01-01 00:00:00.124|10:00:01|\
         10:00:00.123457|10:00:00.124",
        "2|2020-01-01 00:00:01|2020-01-01 00:00:00.123458|2020-01-01 00:00:01.000|10:00:01|\
         10:00:00.123458|10:00:01.000",
        "3|2020-01-01 00:00:01|2020-01-02 00:00:00.000000|2020-01-01 00:00:00.123|10:00:01|\
         24:00:00.000000|10:00:00.123",
        "4|2020-01-01 00:00:00|2020-01-01 00:00:00.000000|NULL|10:00:00|10:00:00.000000|NULL",
    ];
    let rows: Vec<String> = query_rows(&mut s, "select * from m order by k")
        .into_iter()
        .map(|r| {
            r.into_iter()
                .map(|c| c.unwrap_or_else(|| String::from("NULL")))
                .collect::<Vec<_>>()
                .join("|")
        })
        .collect();
    assert_eq!(rows, expected);
    assert_eq!(
        row(
            &mut s,
            "select cast('2020-01-01 00:00:00.1234565' as datetime(6)), \
             cast('10:00:00.1234565' as time(6)), cast('2020-01-01 00:00:00.4999995' as datetime), \
             cast('2020-12-31 23:59:59.9999995' as date), cast('-10:00:00.1234565' as time(6)), \
             cast('10:00:00.' as time)"
        ),
        [
            "2020-01-01 00:00:00.123457",
            "10:00:00.123457",
            "2020-01-01 00:00:01",
            "2021-01-01",
            "-10:00:00.123457",
            "10:00:00"
        ]
    );
    assert_eq!(
        row(
            &mut s,
            "select timestamp('2020-01-01 00:00:00.1234565'), time('10:00:00.1234565'), \
             '2020-01-01 00:00:00.1234565' + interval 0 second, \
             '2020-01-01 00:00:00.1234565' = timestamp('2020-01-01 00:00:00.123457')"
        ),
        [
            "2020-01-01 00:00:00.123457",
            "10:00:00.123457",
            "2020-01-01 00:00:00.123457",
            "1"
        ]
    );
    exec_ok(&mut s, "create table dd (d date)");
    exec_ok(
        &mut s,
        "insert into dd values ('2020-12-31 23:59:59.9999995')",
    );
    assert_eq!(row(&mut s, "select d from dd"), ["2021-01-01"]);
}
