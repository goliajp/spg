use crate::e2e_mysqlwire_query::{auth_open_mode, query_rows, spawn};

#[test]
fn from_unixtime_returns_null_outside_the_mysql_epoch_range() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode(&addr);
    assert_eq!(
        query_rows(
            &mut s,
            "SELECT FROM_UNIXTIME(-1), FROM_UNIXTIME(-0.000001), FROM_UNIXTIME(-1, '%Y'),              FROM_UNIXTIME(0), FROM_UNIXTIME(2147483648), FROM_UNIXTIME(32536771199),              FROM_UNIXTIME(32536771200), FROM_UNIXTIME(32536771200, '%Y')",
        ),
        [vec![
            None,
            None,
            None,
            Some("1970-01-01 00:00:00".into()),
            Some("2038-01-19 03:14:08".into()),
            Some("3001-01-18 23:59:59".into()),
            None,
            None,
        ]],
    );
}
