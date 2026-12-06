use crate::e2e_mysqlwire_binary_int_920::raw_row;
use crate::e2e_mysqlwire_query::{auth_open_mode, exec_ok, query_rows, spawn};

const SETUP: &[&str] = &[
    "CREATE TABLE t (d DATETIME(3))",
    "INSERT INTO t VALUES ('2024-01-01 00:00:00.250'), ('2024-01-02 00:00:00')",
];

#[test]
fn a_microsecond_interval_raises_datetime_result_precision() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode(&addr);
    for sql in SETUP {
        exec_ok(&mut s, sql);
    }
    assert_eq!(
        query_rows(
            &mut s,
            "SELECT DATE_ADD(d, INTERVAL 1 MICROSECOND), DATE_SUB(d, INTERVAL 1 MICROSECOND), DATE_ADD(d, INTERVAL 1 SECOND) FROM t ORDER BY d"
        ),
        [
            [
                "2024-01-01 00:00:00.250001",
                "2024-01-01 00:00:00.249999",
                "2024-01-01 00:00:01.250"
            ],
            [
                "2024-01-02 00:00:00.000001",
                "2024-01-01 23:59:59.999999",
                "2024-01-02 00:00:01.000"
            ],
        ]
        .map(|row| row.map(|value| Some(value.into())).to_vec()),
    );
}

#[test]
fn a_prepared_datetime_contains_the_added_microsecond() {
    let values = raw_row(
        SETUP,
        "SELECT DATE_ADD(d, INTERVAL 1 MICROSECOND) FROM t ORDER BY d",
    );
    let [(ty, datetime)] = values.as_slice() else {
        panic!("expected one datetime column, got {values:?}");
    };
    assert_eq!(*ty, 0x0c);
    assert_eq!(datetime[..8], [11, 0xe8, 0x07, 1, 1, 0, 0, 0]);
    assert_eq!(
        u32::from_le_bytes(datetime[8..].try_into().unwrap()),
        250_001
    );
}

const TIME_SETUP: &[&str] = &[
    "CREATE TABLE t (a TIME, b TIME(2), c TIME(6), n INT)",
    "INSERT INTO t VALUES ('23:59:59', '23:59:59.99', '-02:30:00.000001', 1)",
];

#[test]
fn time_arithmetic_uses_durations_for_clock_units() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode(&addr);
    for sql in TIME_SETUP {
        exec_ok(&mut s, sql);
    }
    let sql = "SELECT DATE_ADD(b, INTERVAL n MICROSECOND) AS a1,
                      DATE_SUB(c, INTERVAL -1 MICROSECOND) AS a2,
                      ADDDATE(a, INTERVAL 1 HOUR) AS a3,
                      SUBDATE(b, INTERVAL 1 MINUTE) AS a4,
                      b + INTERVAL 1 MICROSECOND AS a5,
                      DATE_ADD(b, INTERVAL '1.2' SECOND) AS a6,
                      DATE_ADD(b, INTERVAL 1.8 MICROSECOND) AS a7,
                      DATE_ADD(b, INTERVAL -1.5 MICROSECOND) AS a8 FROM t";
    assert_eq!(
        query_rows(&mut s, sql),
        [[
            "23:59:59.990001",
            "-02:30:00.000000",
            "24:59:59",
            "23:58:59.99",
            "23:59:59.990001",
            "24:00:01.190000",
            "23:59:59.990002",
            "23:59:59.989998",
        ]
        .map(|value| Some(value.into()))]
    );
    assert_eq!(
        query_rows(
            &mut s,
            "SELECT DATE_ADD(TIME '838:59:59', INTERVAL 1 SECOND),
                    DATE_ADD(TIME '-00:00:01', INTERVAL 1 SECOND)"
        ),
        [[None, Some("00:00:00".into())]]
    );
    assert_eq!(
        query_rows(
            &mut s,
            "SELECT DATE_ADD(b, INTERVAL '0' DAY) = DATE_ADD(CURRENT_DATE, INTERVAL '23:59:59.99' HOUR_MICROSECOND),
                    ADDDATE(a, 1) = DATE_ADD(CURRENT_DATE, INTERVAL '1 23:59:59' DAY_SECOND) FROM t"
        ),
        [[Some("1".into()), Some("1".into())]]
    );
}

#[test]
fn time_shift_has_the_same_type_and_precision_at_prepare_and_execution() {
    use crate::e2e_mysqlwire_column_meta_920::{defs, parse_def};
    use crate::e2e_mysqlwire_query::{read_packet, write_packet};
    use crate::e2e_mysqlwire_stmt::send_prepare;

    let (_guard, addr) = spawn();
    let mut s = auth_open_mode(&addr);
    for sql in TIME_SETUP {
        exec_ok(&mut s, sql);
    }
    let sql = "SELECT DATE_ADD(b, INTERVAL 1 MICROSECOND) AS shifted FROM t";
    let expected = [("shifted".into(), 63, 17, 0x0b, 0x80, 6)];
    assert_eq!(defs(&mut s, sql), expected);
    send_prepare(&mut s, sql);
    let prepared = read_packet(&mut s).1;
    assert_eq!(&prepared[5..9], &[1, 0, 0, 0]);
    assert_eq!([parse_def(&read_packet(&mut s).1)], expected);
    assert_eq!(read_packet(&mut s).1[0], 0xfe);
    let mut execute = vec![0x17];
    execute.extend_from_slice(&prepared[1..5]);
    execute.extend_from_slice(&[0, 1, 0, 0, 0]);
    write_packet(&mut s, 0, &execute);
    assert_eq!(read_packet(&mut s).1, [1]);
    assert_eq!([parse_def(&read_packet(&mut s).1)], expected);
    assert_eq!(read_packet(&mut s).1[0], 0xfe);
    assert_eq!(
        read_packet(&mut s).1,
        [0, 0, 12, 0, 0, 0, 0, 0, 23, 59, 59, 0x31, 0x1b, 0x0f, 0]
    );
    assert_eq!(read_packet(&mut s).1[0], 0xfe);
}
