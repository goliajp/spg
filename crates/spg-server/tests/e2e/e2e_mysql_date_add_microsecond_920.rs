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
