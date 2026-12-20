//! 9.2.0 — MySQL's all-zero dates over both MySQL protocols, as MySQL 9.7.4
//! answers: the text rows spell them, the binary rows send them as a value
//! of length 0 that is not NULL, and a bound date of length 0 is one. A
//! script as mysqldump writes it restores them.

use std::net::TcpStream;

use crate::e2e_mysqlwire_binary_int_920::raw_row;
use crate::e2e_mysqlwire_query::{auth_open_mode_with_db, err_of, exec_ok, query_rows, spawn};
use crate::e2e_mysqlwire_stmt::{read_packet, send_prepare, write_packet};

const DATE: u8 = 0x0a;
const DATETIME: u8 = 0x0c;

fn open(addr: &str) -> TcpStream {
    let mut s = auth_open_mode_with_db(addr, "zd");
    exec_ok(&mut s, "set sql_mode = ''");
    exec_ok(
        &mut s,
        "create table z (id int primary key, d date not null, dt datetime(3) not null, \
         ts timestamp null)",
    );
    exec_ok(
        &mut s,
        "insert into z values (1, '0000-00-00', '0000-00-00', '0000-00-00 00:00:00')",
    );
    s
}

/// The first row of `sql`, joined, the warnings after it.
fn answer(s: &mut TcpStream, sql: &str) -> String {
    let mut got = query_rows(s, sql)
        .into_iter()
        .flatten()
        .map(|v| v.unwrap_or_else(|| "NULL".into()))
        .collect::<Vec<_>>()
        .join(",");
    for w in query_rows(s, "show warnings") {
        got = format!("{got} !{}", w[2].clone().unwrap());
    }
    got
}

#[test]
fn a_text_row_spells_it_and_a_string_is_read_with_mysqls_warnings() {
    let (_guard, addr) = spawn();
    let mut s = open(&addr);
    for (sql, want) in [
        (
            "select d, dt, ts from z",
            "0000-00-00,0000-00-00 00:00:00.000,0000-00-00 00:00:00",
        ),
        (
            "select last_day(d) from z",
            "NULL !Truncated incorrect date value: '0000-00-00'",
        ),
        (
            "select dayofweek(d), d + interval 1 day from z",
            "NULL,NULL",
        ),
        (
            "select year('0000-00-00'), month('00-00-00'), date('0000-00-00 00:00:00'), \
             cast('0000-00-00' as datetime)",
            "0,0,0000-00-00,0000-00-00 00:00:00",
        ),
        (
            "select dayofweek('0000-00-00')",
            "NULL !Truncated incorrect date value: '0000-00-00'",
        ),
        (
            "select '0000-00-00' + interval 1 day",
            "NULL !Incorrect datetime value: '0000-00-00'",
        ),
    ] {
        assert_eq!(answer(&mut s, sql), want, "{sql}");
    }
    // a timestamp's zero is no instant, so no time zone moves it
    exec_ok(&mut s, "set time_zone = '+09:00'");
    assert_eq!(
        answer(&mut s, "select ts, unix_timestamp(ts) from z"),
        "0000-00-00 00:00:00,0"
    );
}

#[test]
fn a_binary_row_sends_length_zero_and_no_null_bit() {
    let setup = [
        "SET sql_mode = ''",
        "CREATE TABLE z (d date, dt datetime, ts timestamp NULL)",
        "INSERT INTO z VALUES (0, 0, 0)",
    ];
    // raw_row reads each value where the NULL bitmap leaves it
    assert_eq!(
        raw_row(&setup, "SELECT dt, dt FROM z"),
        [(DATETIME, vec![0]), (DATETIME, vec![0])]
    );
    assert_eq!(
        raw_row(&setup, "SELECT d IS NULL, dt IS NULL, dt FROM z")[2],
        (DATETIME, vec![0])
    );
}

/// Runs the prepared `sql` with each parameter's type and bytes.
fn execute(s: &mut TcpStream, sql: &str, params: &[(u8, &[u8])]) -> Vec<u8> {
    send_prepare(s, sql);
    let (_, ok) = read_packet(s);
    assert_eq!(ok[0], 0, "{sql}: {}", String::from_utf8_lossy(&ok));
    for _ in 0..=params.len() {
        let _ = read_packet(s);
    }
    let mut p = vec![0x17];
    p.extend_from_slice(&ok[1..5]);
    p.push(0);
    p.extend_from_slice(&1u32.to_le_bytes());
    p.extend(std::iter::repeat_n(0, params.len().div_ceil(8)));
    p.push(1);
    params.iter().for_each(|(ty, _)| p.extend([*ty, 0]));
    params.iter().for_each(|(_, b)| p.extend_from_slice(b));
    write_packet(s, 0, &p);
    read_packet(s).1
}

#[test]
fn a_bound_date_of_length_zero_is_read_by_the_sql_mode() {
    let (_guard, addr) = spawn();
    let mut s = open(&addr);
    let insert = "insert into z values (?, ?, ?, null)";
    let id = |n: i32| n.to_le_bytes();
    let ok = execute(
        &mut s,
        insert,
        &[(0x03, &id(2)), (DATE, &[0]), (DATETIME, &[0])],
    );
    assert_eq!(ok[0], 0, "{}", String::from_utf8_lossy(&ok));
    let ok = execute(
        &mut s,
        insert,
        &[
            (0x03, &id(3)),
            (DATE, &[4, 0xe4, 7, 2, 29]),
            (DATETIME, &[7, 0xe4, 7, 2, 29, 1, 2, 3]),
        ],
    );
    assert_eq!(ok[0], 0, "{}", String::from_utf8_lossy(&ok));
    assert_eq!(
        answer(&mut s, "select d, dt from z where id > 1 order by id"),
        "0000-00-00,0000-00-00 00:00:00.000,2020-02-29,2020-02-29 01:02:03.000"
    );
    exec_ok(&mut s, "set sql_mode = default");
    let err = execute(
        &mut s,
        insert,
        &[(0x03, &id(4)), (DATE, &[0]), (DATETIME, &[0])],
    );
    assert_eq!(err[0], 0xff);
    assert_eq!(u16::from_le_bytes([err[1], err[2]]), 1292);
}

#[test]
fn a_dump_restores_it_in_the_mode_mysqldump_sets() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode_with_db(&addr, "zd");
    let table = "CREATE TABLE `g` (`id` int NOT NULL, `d` date NOT NULL DEFAULT '2000-01-01', \
                 `dt` datetime NOT NULL, PRIMARY KEY (`id`))";
    exec_ok(&mut s, table);
    let row = "INSERT INTO `g` VALUES (1,'0000-00-00','0000-00-00 00:00:00'),\
               (2,'2020-01-02','2020-01-02 03:04:05')";
    // the default mode refuses the row
    assert_eq!(err_of(&mut s, row).0, 1292);
    exec_ok(
        &mut s,
        "/*!40101 SET @OLD_SQL_MODE=@@SQL_MODE, SQL_MODE='NO_AUTO_VALUE_ON_ZERO' */",
    );
    exec_ok(&mut s, row);
    exec_ok(&mut s, "/*!40101 SET SQL_MODE=@OLD_SQL_MODE */");
    assert_eq!(
        answer(&mut s, "select * from g order by id"),
        "1,0000-00-00,0000-00-00 00:00:00,2,2020-01-02,2020-01-02 03:04:05"
    );
}
