//! 9.2.0 — a client that takes CLIENT_FOUND_ROWS is told the rows an UPDATE
//! matched, in the OK packet and by ROW_COUNT(); SPG advertised the flag and
//! answered the rows changed. INSERT … ON DUPLICATE KEY UPDATE counts a row
//! left as it was once. Expected answers are MySQL 9.7.4's.

use std::net::TcpStream;

use crate::common;
use crate::e2e_mysql_nonstrict_update_null_920::{read_counts, rows, update};
use crate::e2e_mysqlwire_query::{
    build_handshake_response, exec_ok, read_lenenc, read_packet, send_query, spawn, write_packet,
};
use crate::e2e_mysqlwire_stmt::{read_prepare_ok, send_prepare};

fn connect(addr: &str, found_rows: bool) -> TcpStream {
    let mut s = common::connect_to(addr);
    read_packet(&mut s);
    let mut hello = build_handshake_response("anyone");
    hello[0] |= if found_rows { 2 } else { 0 };
    write_packet(&mut s, 1, &hello);
    assert_eq!(read_packet(&mut s).1[0], 0);
    s
}

fn affected(s: &mut TcpStream) -> u64 {
    let (_, p) = read_packet(s);
    assert_eq!(p[0], 0, "{}", String::from_utf8_lossy(&p));
    read_lenenc(&p, 1).0
}

/// The affected rows of `sql`, by a text query or by a prepared statement,
/// which ROW_COUNT() must repeat.
fn run(s: &mut TcpStream, sql: &str, prepared: bool) -> u64 {
    if prepared {
        execute(s, sql);
    } else {
        send_query(s, sql);
    }
    let n = affected(s);
    let again = rows(s, "SELECT ROW_COUNT()");
    assert_eq!(again, [n.to_string()], "{sql} prepared {prepared}");
    n
}

/// Prepare `sql`, which has no parameters, and ask for its execution.
pub(crate) fn execute(s: &mut TcpStream, sql: &str) {
    send_prepare(s, sql);
    let (id, ..) = read_prepare_ok(s);
    let mut p = vec![0x17];
    p.extend_from_slice(&id.to_le_bytes());
    p.extend_from_slice(&[0, 1, 0, 0, 0]);
    write_packet(s, 0, &p);
}

#[test]
fn an_update_answers_the_rows_it_matched() {
    let (_guard, addr) = spawn();
    let mut plain = connect(&addr, false);
    for sql in [
        "SET sql_mode = ''",
        "CREATE TABLE t (id INT PRIMARY KEY, n INT NOT NULL UNIQUE, s VARCHAR(9), \
         ts DATETIME NULL ON UPDATE CURRENT_TIMESTAMP)",
        "INSERT INTO t (id, n, s) VALUES (1, 1, 'a'), (2, 2, 'b'), (3, 3, 'c')",
        "CREATE TABLE u (id INT PRIMARY KEY, v INT)",
        "INSERT INTO u VALUES (1, 1), (2, 2), (3, 4)",
        "CREATE VIEW w AS SELECT * FROM t",
        "CREATE TABLE z (n INT NOT NULL)",
        "INSERT INTO z VALUES (0), (7)",
    ] {
        exec_ok(&mut plain, sql);
    }
    let mut found = connect(&addr, true);
    exec_ok(&mut found, "SET sql_mode = ''");
    for prepared in [false, true] {
        for (sql, changed, matched) in [
            ("UPDATE t SET n = n", 0, 3),
            ("UPDATE t SET n = n WHERE id = 1", 0, 1),
            ("UPDATE t SET n = n LIMIT 2", 0, 2),
            ("UPDATE t SET n = n ORDER BY id DESC LIMIT 2", 0, 2),
            ("UPDATE t SET s = 'y' WHERE id = 99", 0, 0),
            // the rows IGNORE leaves out are matched too
            ("UPDATE IGNORE t SET n = 2", 0, 3),
            ("UPDATE t JOIN u ON t.id = u.id SET t.s = t.s", 0, 3),
            ("UPDATE t, u SET t.s = t.s WHERE t.id = 1", 0, 1),
            ("UPDATE w SET s = s", 0, 3),
        ] {
            assert_eq!(run(&mut plain, sql, prepared), changed, "{sql}");
            assert_eq!(run(&mut found, sql, prepared), matched, "{sql}");
        }
        assert_eq!(rows(&mut found, "SELECT COUNT(ts) FROM t"), ["0"]);
        // the packet's text still tells the two apart
        let again = "UPDATE z SET n = NULL";
        exec_ok(&mut found, again);
        if prepared {
            execute(&mut found, again);
        } else {
            send_query(&mut found, again);
        }
        assert_eq!(read_counts(&mut found), (2, 2, 2, 0));
        assert_eq!(update(&mut plain, again), (0, 2, 2));
        let one = "UPDATE t SET s = IF(id = 1, CONCAT(s, 'x'), s)";
        assert_eq!(run(&mut plain, one, prepared), 1);
        assert_eq!(run(&mut found, one, prepared), 3);
        exec_ok(&mut plain, "UPDATE t SET ts = NULL");
    }
}

#[test]
fn an_upsert_counts_an_unchanged_row_once() {
    let (_guard, addr) = spawn();
    let info = |s: &mut TcpStream, sql: &str| {
        send_query(s, sql);
        let (_, p) = read_packet(s);
        assert_eq!(p[0], 0, "{}", String::from_utf8_lossy(&p));
        let text = String::from_utf8_lossy(&p).into_owned();
        let at = text.find("Duplicates: ").unwrap() + "Duplicates: ".len();
        (read_lenenc(&p, 1).0, text[at..=at].to_string())
    };
    for (found_rows, unchanged, mixed) in [(false, 0, 1), (true, 1, 2)] {
        let mut s = connect(&addr, found_rows);
        for prepared in [false, true] {
            for sql in [
                "DROP TABLE IF EXISTS t",
                "CREATE TABLE t (id INT PRIMARY KEY, s VARCHAR(9))",
                "INSERT INTO t VALUES (1, 'k'), (2, 'b')",
            ] {
                exec_ok(&mut s, sql);
            }
            let upsert = |id: u8, s: &str| {
                format!("INSERT INTO t VALUES ({id}, 'q') ON DUPLICATE KEY UPDATE s = '{s}'")
            };
            assert_eq!(run(&mut s, &upsert(1, "k"), prepared), unchanged);
            assert_eq!(run(&mut s, &upsert(1, "z"), prepared), 2);
            assert_eq!(run(&mut s, &upsert(9, "z"), prepared), 1);
            // one unchanged, one changed, one new
            let three = "INSERT INTO t VALUES (1, 'q'), (2, 'q'), (3, 'q') \
                         ON DUPLICATE KEY UPDATE s = 'z'";
            assert_eq!(info(&mut s, three), (3 + unchanged, mixed.to_string()));
            let ignored = "INSERT IGNORE INTO t VALUES (1, 'q'), (20, 'q')";
            assert_eq!(run(&mut s, ignored, prepared), 1);
            assert_eq!(
                run(&mut s, "REPLACE INTO t VALUES (1, 'other')", prepared),
                2
            );
            assert_eq!(run(&mut s, "DELETE FROM t WHERE id < 3", prepared), 2);
        }
    }
}
