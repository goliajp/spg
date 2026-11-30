//! 9.2.0 — the column type of a sum on the MySQL wire is the kind of the
//! value it carries, as MySQL 9.7 declares it: `sum(decimal_col)` and
//! `sum(int_col)` are NEWDECIMAL, a sum of floats DOUBLE. SPG declared it LONGLONG while sending `3.75`, so a client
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
    // a sum of floats is a DOUBLE, and of integers a DECIMAL, as MySQL's
    assert_eq!(query_scalar(&mut my, "SELECT SUM(r) FROM n"), "1.25");
    const DOUBLE: u8 = 0x05;
    let defs = column_defs(
        &mut my,
        "SELECT SUM(r) AS r, SUM(i) AS i, AVG(i) AS a FROM n",
    );
    let want =
        [("r", DOUBLE), ("i", NEWDECIMAL), ("a", NEWDECIMAL)].map(|(n, t)| (n.to_string(), t));
    assert_eq!(defs, want);
    assert_eq!(query_scalar(&mut my, "SELECT SUM(i) FROM n"), "3");
    assert_eq!(query_scalar(&mut my, "SELECT AVG(i) FROM n"), "1.5000");
    // a decimal subquery keeps its column's digits (its value is read before
    // the statement runs)
    let def = crate::e2e_mysqlwire_column_meta_920::defs(
        &mut my,
        "SELECT (SELECT d FROM n LIMIT 1) AS q",
    );
    assert_eq!((def[0].3, def[0].5), (NEWDECIMAL, 2));
}

/// In a prepared statement's binary row a value is encoded as its
/// column says: a sum of integers as DECIMAL text, a sum of floats as an
/// 8-byte DOUBLE. A value of another kind than its column (a BIGINT under
/// NEWDECIMAL) puts the row out of step.
#[test]
fn a_sum_s_binary_value_is_its_column_s_kind() {
    use crate::e2e_mysqlwire_stmt::{
        auth_open, read_lenenc_string, read_packet, send_prepare, send_query, spawn, write_packet,
    };
    let (_guard, addr) = spawn();
    let mut s = auth_open(&addr);
    for q in [
        "CREATE TABLE n (i int, r float)",
        "INSERT INTO n VALUES (1, 0.5), (2, 0.75)",
    ] {
        send_query(&mut s, q);
        let _ = read_packet(&mut s);
    }
    send_prepare(&mut s, "SELECT SUM(i), SUM(r) FROM n");
    let (_, ok) = read_packet(&mut s);
    let stmt_id = u32::from_le_bytes(ok[1..5].try_into().unwrap());
    let columns = u16::from_le_bytes(ok[5..7].try_into().unwrap());
    for _ in 0..=columns {
        let _ = read_packet(&mut s);
    }
    let mut exec = vec![0x17];
    exec.extend_from_slice(&stmt_id.to_le_bytes());
    exec.push(0);
    exec.extend_from_slice(&1u32.to_le_bytes());
    write_packet(&mut s, 0, &exec);
    let (_, count) = read_packet(&mut s);
    for _ in 0..count[0] {
        let _ = read_packet(&mut s);
    }
    let _ = read_packet(&mut s); // EOF
    let (_, row) = read_packet(&mut s);
    let at = 1 + (2 + 7 + 2) / 8;
    let (sum_i, used) = read_lenenc_string(&row, at);
    assert_eq!(sum_i, b"3");
    let sum_r = f64::from_le_bytes(row[at + used..at + used + 8].try_into().unwrap());
    assert!((sum_r - 1.25).abs() < 1e-9, "{sum_r}");
}

/// Under MySQL, `max(userId)` over a column declared `userId` has the
/// column's type, as in MySQL 9.7.2: SPG kept the declared spelling and
/// folded the reference, so describing the call found no column and
/// answered text. A string's maximum keeps the column's definition too.
#[test]
fn an_aggregate_over_a_mixed_case_column_keeps_its_type() {
    let (_guard, addr) = crate::e2e_mysqlwire_query::spawn();
    let mut s = crate::e2e_mysqlwire_query::auth_open_mode(&addr);
    exec_ok(&mut s, "create table u (userId int, Amt decimal(5,2))");
    exec_ok(&mut s, "insert into u values (12, 1.5)");
    let ty = |s: &mut std::net::TcpStream, sql: &str| column_defs(s, sql)[0].1;
    let int = ty(&mut s, "select userId from u");
    let dec = ty(&mut s, "select Amt from u");
    for (sql, want) in [
        ("select max(userId) from u", int),
        ("select min(userId) from u", int),
        ("select max(Amt) from u", dec),
    ] {
        assert_eq!(ty(&mut s, sql), want, "{sql}");
    }
    let both = column_defs(&mut s, "select count(*) as Total, max(userId) from u");
    assert_eq!(both[1].1, int);
    // a string's max is defined as the column is, of its length (PG's is text)
    exec_ok(&mut s, "create table w (v varchar(5))");
    let def = |s: &mut std::net::TcpStream, sql: &str| {
        let d = crate::e2e_mysqlwire_column_meta_920::defs(s, sql).remove(0);
        (d.3, d.2)
    };
    assert_eq!(
        def(&mut s, "select max(v) from w"),
        def(&mut s, "select v from w")
    );
}
