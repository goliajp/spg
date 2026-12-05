use crate::e2e_mysqlwire_query::{
    auth_open_mode_with_db, exec_ok, query_rows, query_scalar, spawn,
};

#[test]
fn mysql_compound_interval_units_read_their_own_fields() {
    let (_guard, addr) = spawn();
    let mut stream = auth_open_mode_with_db(&addr, "compound_interval");
    for (sql, expected) in [
        (
            "select timestamp '2020-01-01 01:00:00' + interval '1:30' minute_second",
            "2020-01-01 01:01:30",
        ),
        (
            "select date_add('2020-01-01 01:00:00', interval '1 2' day_hour)",
            "2020-01-02 03:00:00",
        ),
        (
            "select date_add(date '2020-01-31', interval '1-2' year_month)",
            "2021-03-31",
        ),
        (
            "select date_add('2020-01-01 00:00:00', interval '1.5' second_microsecond)",
            "2020-01-01 00:00:01.500000",
        ),
        (
            "select '2020-01-01 00:00:00' + interval '1:2:3' hour_second",
            "2020-01-01 01:02:03",
        ),
        (
            "select timestamp '2020-01-01 01:00:00' - interval (concat('1', ':30')) minute_second",
            "2020-01-01 00:58:30",
        ),
        (
            "select date '2020-01-01' + interval 2 second_microsecond",
            "2020-01-01 00:00:00.200000",
        ),
    ] {
        assert_eq!(query_scalar(&mut stream, sql), expected, "{sql}");
    }
    exec_ok(&mut stream, "create table units (id int, qty varchar(20))");
    exec_ok(
        &mut stream,
        "insert into units values (1,'1:30'), (2,'-1:30'), (3,null)",
    );
    assert_eq!(
        query_rows(
            &mut stream,
            "select timestamp '2020-01-01 01:00:00' + interval qty minute_second from units order by id"
        ),
        [
            [Some("2020-01-01 01:01:30".into())],
            [Some("2020-01-01 00:58:30".into())],
            [None]
        ]
    );
}
