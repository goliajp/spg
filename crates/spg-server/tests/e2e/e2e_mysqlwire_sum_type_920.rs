//! 9.2.0 — the column type of a sum on the MySQL wire is the kind of the
//! value it carries: `sum(decimal_col)` is NEWDECIMAL, as MySQL 9.7
//! declares it. SPG declared it LONGLONG while sending `3.75`, so a client
//! that reads a value by its declared type (JDBC's getObject) failed to
//! parse it as an integer.

use std::time::Duration;

use crate::common;
use crate::e2e_mysqlwire_query::{auth_open_mode_with_db, column_defs, exec_ok, query_scalar};
use crate::e2e_table_locks_920::unique_dir;

#[test]
fn a_sum_of_decimals_is_declared_a_decimal() {
    let dir = unique_dir();
    let (raw, addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("d.spgdb"))
        .with_mysqlwire()
        .spawn();
    let _guard = common::ChildGuard(raw);
    let mut my = auth_open_mode_with_db(&addrs.mysqlwire.expect("mysql"), "app");
    my.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
    exec_ok(&mut my, "CREATE TABLE n (i int, d decimal(5,2), r float)");
    exec_ok(
        &mut my,
        "INSERT INTO n VALUES (1, 1.5, 0.5), (2, 2.25, 0.75)",
    );
    assert_eq!(query_scalar(&mut my, "SELECT SUM(d) FROM n"), "3.75");
    const NEWDECIMAL: u8 = 0xf6;
    for sql in [
        "SELECT SUM(d) AS s FROM n",
        "SELECT SUM(d) AS s FROM n GROUP BY i",
    ] {
        assert_eq!(
            column_defs(&mut my, sql),
            [("s".to_string(), NEWDECIMAL)],
            "{sql}"
        );
    }
    // a sum of floats is a float (MySQL widens it to DOUBLE; SPG keeps FLOAT)
    assert_eq!(query_scalar(&mut my, "SELECT SUM(r) FROM n"), "1.25");
    const FLOAT: u8 = 0x04;
    assert_eq!(
        column_defs(&mut my, "SELECT SUM(r) AS s FROM n"),
        [("s".to_string(), FLOAT)]
    );
}
