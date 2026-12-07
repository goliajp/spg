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

#[test]
fn mysql_compound_intervals_shift_time_as_a_duration() {
    let (_guard, addr) = spawn();
    let mut stream = auth_open_mode_with_db(&addr, "compound_duration");
    for (sql, expected) in [
        (
            "select time '01:00:00' + interval '1:30' minute_second",
            "01:01:30",
        ),
        (
            "select time '23:59:30' + interval '1:30' minute_second",
            "24:01:00",
        ),
        (
            "select time '00:00:01' - interval '1:30' minute_second",
            "-00:01:29",
        ),
        (
            "select date_add(time '01:00:00', interval '1:30' minute_second)",
            "01:01:30",
        ),
        (
            "select time '01:00:00' + interval '1 2' day_hour = date_add(current_date, interval '1 3' day_hour)",
            "1",
        ),
    ] {
        assert_eq!(query_scalar(&mut stream, sql), expected, "{sql}");
    }
    assert_eq!(
        query_rows(
            &mut stream,
            "select time '838:59:59' + interval '0:01' minute_second"
        ),
        [[None]]
    );
    assert_eq!(
        query_rows(&mut stream, "show warnings"),
        [[
            Some("Warning".into()),
            Some("6527".into()),
            Some(
                "TIME value is out of range in '(TIME'838:59:59' + interval '0:01' minute_second)'"
                    .into()
            )
        ]]
    );
}

#[test]
fn mysql_excess_interval_fields_warn_once_per_evaluated_datetime() {
    let (_guard, addr) = spawn();
    let mut stream = auth_open_mode_with_db(&addr, "compound_warning");
    let date = "timestamp '2020-01-01 01:00:00'";
    let literal_warning = vec![
        Some("Warning".into()),
        Some("6527".into()),
        Some(
            "DATETIME value is out of range in '(TIMESTAMP'2020-01-01 01:00:00' + interval '1:2:3' minute_second)'"
                .into(),
        ),
    ];
    for expr in [
        format!("{date} + interval '1:2:3' minute_second"),
        format!("interval '1:2:3' minute_second + {date}"),
    ] {
        assert_eq!(query_rows(&mut stream, &format!("select {expr}")), [[None]]);
        assert_eq!(
            query_rows(&mut stream, "show warnings").as_slice(),
            std::slice::from_ref(&literal_warning)
        );
    }

    exec_ok(
        &mut stream,
        "create table q (id int primary key, qty varchar(32), t datetime)",
    );
    exec_ok(
        &mut stream,
        "insert into q values (1,'1:2:3','2020-01-01 01:00:00'),
         (2,'1:30','2020-01-01 01:00:00'), (3,null,'2020-01-01 01:00:00'),
         (4,'4:5:6',null), (5,'1:2:3','2020-01-01 01:00:00')",
    );
    let row_warning = [
        Some("Warning".into()),
        Some("6527".into()),
        Some(
            "DATETIME value is out of range in '(`compound_warning`.`q`.`t` + interval `compound_warning`.`q`.`qty` minute_second)'"
                .into(),
        ),
    ];
    for expr in [
        "t + interval qty minute_second",
        "date_add(t, interval qty minute_second)",
    ] {
        assert_eq!(
            query_rows(&mut stream, &format!("select {expr} from q order by id")),
            [
                [None],
                [Some("2020-01-01 01:01:30".into())],
                [None],
                [None],
                [None]
            ]
        );
        assert_eq!(
            query_rows(&mut stream, "show warnings"),
            [row_warning.clone(), row_warning.clone()]
        );
    }
    assert_eq!(
        query_rows(
            &mut stream,
            "select time '01:00:00' - interval '1:2:3' minute_second",
        ),
        [[None]]
    );
    assert_eq!(
        query_rows(&mut stream, "show warnings"),
        Vec::<Vec<Option<String>>>::new()
    );
}

#[test]
fn mysql_oversized_interval_digit_group_warns_for_datetime() {
    use crate::e2e_mysqlwire_query::{read_packet, write_packet};
    use crate::e2e_mysqlwire_stmt::{read_prepare_ok, send_prepare};

    let (_guard, addr) = spawn();
    let mut stream = auth_open_mode_with_db(&addr, "compound_overflow");
    for digits in ["92233720368547758080", "-92233720368547758080"] {
        let sql =
            format!("SELECT timestamp '2020-01-01 01:00:00' + interval '{digits}' minute_second");
        let warning = [[
            Some("Warning".into()),
            Some("6527".into()),
            Some(format!(
                "DATETIME value is out of range in '(TIMESTAMP'2020-01-01 01:00:00' + interval '{digits}' minute_second)'"
            )),
        ]];
        assert_eq!(query_rows(&mut stream, &sql), [[None]]);
        assert_eq!(query_rows(&mut stream, "SHOW WARNINGS"), warning);

        send_prepare(&mut stream, &sql);
        let (id, columns, params) = read_prepare_ok(&mut stream);
        assert_eq!((columns, params), (1, 0));
        let mut execute = vec![0x17];
        execute.extend_from_slice(&id.to_le_bytes());
        execute.extend_from_slice(&[0, 1, 0, 0, 0]);
        write_packet(&mut stream, 0, &execute);
        assert_eq!(read_packet(&mut stream).1, [1]);
        read_packet(&mut stream);
        assert_eq!(read_packet(&mut stream).1[0], 0xfe);
        assert_eq!(read_packet(&mut stream).1, [0, 4]);
        let eof = read_packet(&mut stream).1;
        assert_eq!(&eof[..3], &[0xfe, 1, 0]);
        assert_eq!(query_rows(&mut stream, "SHOW WARNINGS"), warning);
    }
    assert_eq!(
        query_rows(
            &mut stream,
            "SELECT date '2020-01-01' + interval '92233720368547758080' year_month"
        ),
        [[None]]
    );
    assert_eq!(
        query_rows(&mut stream, "SHOW WARNINGS"),
        Vec::<Vec<Option<String>>>::new()
    );
}
