//! 9.2.0 — a MySQL statement that fails inside a transaction undoes only
//! itself; a deadlock rolls the whole transaction back.
//!
//! Measured on MySQL 9.7.2: `BEGIN; INSERT 1; INSERT 1 (duplicate); INSERT
//! 2; COMMIT` commits 1 and 2, and `INSERT (3), (1)` failing on the second
//! row leaves no 3. SPG applied PostgreSQL's rule to MySQL sessions: the
//! failure aborted the block, the next INSERT was refused, and the COMMIT
//! rolled back the row the client had been told was inserted.

use crate::common;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::{Path, PathBuf};
use std::time::Duration;

fn unique_dir(tag: &str) -> PathBuf {
    let nanos = crate::common::unique_nanos();
    let p = common::tmp_base().join(format!("spg-mysql-stmt-rollback-{tag}-{nanos}"));
    std::fs::create_dir_all(&p).unwrap();
    p
}

fn read_packet(s: &mut TcpStream) -> Vec<u8> {
    let mut hdr = [0u8; 4];
    s.read_exact(&mut hdr).expect("read header");
    let len = u32::from(hdr[0]) | (u32::from(hdr[1]) << 8) | (u32::from(hdr[2]) << 16);
    let mut payload = vec![0u8; len as usize];
    s.read_exact(&mut payload).expect("read payload");
    payload
}

fn write_packet(s: &mut TcpStream, seqno: u8, payload: &[u8]) {
    let len = payload.len() as u32;
    s.write_all(&[len as u8, (len >> 8) as u8, (len >> 16) as u8, seqno])
        .unwrap();
    s.write_all(payload).unwrap();
}

fn connect(addr: &str) -> TcpStream {
    let mut s = common::connect_to(addr);
    s.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
    let _greeting = read_packet(&mut s);
    let caps: u32 = 0x0000_0200 | 0x0000_8000 | 0x0008_0000;
    let mut p = caps.to_le_bytes().to_vec();
    p.extend_from_slice(&16_777_215u32.to_le_bytes());
    p.push(0xff);
    p.extend_from_slice(&[0u8; 23]);
    p.extend_from_slice(b"anyone\0\0mysql_native_password\0");
    write_packet(&mut s, 1, &p);
    assert_eq!(read_packet(&mut s)[0], 0x00, "auth");
    s
}

fn lenenc(buf: &[u8], pos: usize) -> (u64, usize) {
    match buf[pos] {
        0xfc => (
            u64::from(u16::from_le_bytes([buf[pos + 1], buf[pos + 2]])),
            3,
        ),
        n => (u64::from(n), 1),
    }
}

/// Run `sql`: `Ok(rows of the first column)` or `Err(errno)`.
fn run(s: &mut TcpStream, sql: &str) -> Result<Vec<String>, u16> {
    let mut p = vec![0x03];
    p.extend_from_slice(sql.as_bytes());
    write_packet(s, 0, &p);
    let first = read_packet(s);
    match first[0] {
        0x00 => return Ok(Vec::new()),
        0xff => return Err(u16::from_le_bytes([first[1], first[2]])),
        _ => {}
    }
    let (cols, _) = lenenc(&first, 0);
    for _ in 0..cols {
        read_packet(s);
    }
    assert_eq!(read_packet(s)[0], 0xfe, "EOF after the column definitions");
    let mut rows = Vec::new();
    loop {
        let pkt = read_packet(s);
        if pkt[0] == 0xfe && pkt.len() < 9 {
            return Ok(rows);
        }
        let (n, c) = lenenc(&pkt, 0);
        rows.push(String::from_utf8_lossy(&pkt[c..c + n as usize]).into_owned());
    }
}

fn ok(s: &mut TcpStream, sql: &str) -> Vec<String> {
    run(s, sql).unwrap_or_else(|e| panic!("{sql}: errno {e}"))
}

fn spawn(dir: &Path) -> (common::ChildGuard, String) {
    let (raw, addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("d.spgdb"))
        .arg("-")
        .arg_path(&dir.join("d.wal"))
        .with_mysqlwire()
        .spawn();
    (
        common::ChildGuard(raw),
        addrs.mysqlwire.expect("mysql-wire"),
    )
}

#[test]
fn a_failed_statement_undoes_itself_and_the_transaction_goes_on() {
    let dir = unique_dir("stmt");
    {
        let (_g, addr) = spawn(&dir);
        let mut s = connect(&addr);
        ok(&mut s, "CREATE TABLE sp (id INT PRIMARY KEY)");
        ok(&mut s, "BEGIN");
        ok(&mut s, "INSERT INTO sp VALUES (1)");
        assert_eq!(run(&mut s, "INSERT INTO sp VALUES (3), (1)"), Err(1062));
        ok(&mut s, "INSERT INTO sp VALUES (2)");
        ok(&mut s, "COMMIT");
        assert_eq!(ok(&mut s, "SELECT id FROM sp ORDER BY id"), ["1", "2"]);
    }
    let (_g, addr) = spawn(&dir);
    let mut s = connect(&addr);
    assert_eq!(
        ok(&mut s, "SELECT id FROM sp ORDER BY id"),
        ["1", "2"],
        "a restart answers what the live server did"
    );
}

/// Two transactions each hold a row the other wants: the one that loses
/// gets MySQL's 1213 with its whole transaction rolled back, and can go on
/// using the connection; the winner commits.
#[test]
fn a_deadlock_rolls_the_losers_transaction_back() {
    let dir = unique_dir("deadlock");
    let (_g, addr) = spawn(&dir);
    let mut a = connect(&addr);
    let mut b = connect(&addr);
    ok(&mut a, "CREATE TABLE d (id INT PRIMARY KEY, v INT)");
    ok(&mut a, "INSERT INTO d VALUES (1, 0), (2, 0), (3, 0)");
    ok(&mut a, "BEGIN");
    ok(&mut a, "UPDATE d SET v = 1 WHERE id = 1");
    ok(&mut b, "BEGIN");
    ok(&mut b, "UPDATE d SET v = 2 WHERE id = 3");
    ok(&mut b, "UPDATE d SET v = 2 WHERE id = 2");
    let waiter = std::thread::spawn(move || {
        let r = run(&mut a, "UPDATE d SET v = 1 WHERE id = 2");
        (a, r)
    });
    std::thread::sleep(Duration::from_millis(300));
    let rb = run(&mut b, "UPDATE d SET v = 2 WHERE id = 1");
    let (mut a, ra) = if rb.is_err() {
        // B lost: its rows are free and A's wait ends.
        waiter.join().unwrap()
    } else {
        waiter.join().unwrap()
    };
    let (winner, loser_err) = match (ra, rb) {
        (Ok(_), Err(e)) => ('a', e),
        (Err(e), Ok(_)) => ('b', e),
        other => panic!("exactly one side loses the deadlock: {other:?}"),
    };
    assert_eq!(loser_err, 1213, "MySQL's ER_LOCK_DEADLOCK");
    let (w, l) = if winner == 'a' {
        (&mut a, &mut b)
    } else {
        (&mut b, &mut a)
    };
    ok(l, "SELECT 1");
    ok(w, "COMMIT");
    ok(l, "COMMIT");
    let v = if winner == 'a' { "1" } else { "2" };
    // the winner's waiting update went through once the loser's rows were free
    let expect: Vec<&str> = if winner == 'a' {
        vec!["1", v, "0"]
    } else {
        vec!["2", v, "2"]
    };
    assert_eq!(
        ok(&mut a, "SELECT v FROM d ORDER BY id"),
        expect,
        "only the winner's updates remain"
    );
}

/// A row-lock wait runs out of `innodb_lock_wait_timeout`: MySQL's 1205,
/// the statement fails alone and the transaction commits the rest. NOWAIT
/// is 3572. (Measured on MySQL 9.7.2; the MySQL wire used to wait forever
/// and numbered both 1064.)
#[test]
fn a_lock_wait_timeout_fails_the_statement_alone() {
    let dir = unique_dir("locktimeout");
    let (_g, addr) = spawn(&dir);
    let mut a = connect(&addr);
    let mut b = connect(&addr);
    ok(&mut a, "CREATE TABLE w (id INT PRIMARY KEY, v INT)");
    ok(&mut a, "INSERT INTO w VALUES (1, 0)");
    assert_eq!(ok(&mut b, "SELECT @@innodb_lock_wait_timeout"), ["50"]);
    ok(&mut a, "BEGIN");
    ok(&mut a, "UPDATE w SET v = 1 WHERE id = 1");
    ok(&mut b, "SET innodb_lock_wait_timeout = 1");
    ok(&mut b, "BEGIN");
    ok(&mut b, "INSERT INTO w VALUES (2, 0)");
    assert_eq!(run(&mut b, "UPDATE w SET v = 2 WHERE id = 1"), Err(1205));
    assert_eq!(
        run(&mut b, "SELECT id FROM w WHERE id = 1 FOR UPDATE NOWAIT"),
        Err(3572)
    );
    ok(&mut b, "INSERT INTO w VALUES (3, 0)");
    ok(&mut b, "COMMIT");
    ok(&mut a, "COMMIT");
    assert_eq!(ok(&mut a, "SELECT id FROM w ORDER BY id"), ["1", "2", "3"]);
}

/// A lock wait that times out (1205) undoes its statement alone: the rows and
/// tables the transaction locked before it stay locked until its end.
#[test]
fn a_lock_wait_timeout_leaves_the_transactions_locks() {
    let dir = unique_dir("wait");
    let (_g, addr) = spawn(&dir);
    let mut s = connect(&addr);
    let mut holder = connect(&addr);
    let mut third = connect(&addr);
    ok(&mut s, "CREATE TABLE k (id INT PRIMARY KEY)");
    ok(&mut s, "CREATE TABLE r (id INT PRIMARY KEY)");
    ok(&mut s, "INSERT INTO r VALUES (1)");
    for c in [&mut s, &mut third] {
        ok(c, "SET innodb_lock_wait_timeout = 1");
        ok(c, "SET lock_wait_timeout = 1");
    }
    ok(&mut holder, "BEGIN");
    ok(&mut holder, "INSERT INTO k VALUES (1)");
    ok(&mut s, "BEGIN");
    ok(&mut s, "SELECT id FROM r FOR UPDATE");
    assert_eq!(run(&mut s, "INSERT INTO k VALUES (1)"), Err(1205));
    let row = run(&mut third, "SELECT id FROM r FOR UPDATE");
    assert_eq!(row, Err(1205), "the row");
    let table = run(&mut third, "ALTER TABLE r ADD COLUMN w INT");
    assert_eq!(table, Err(1205), "the table");
    ok(&mut s, "COMMIT");
    assert_eq!(ok(&mut third, "SELECT id FROM r FOR UPDATE"), ["1"]);
    ok(&mut third, "ALTER TABLE r ADD COLUMN w INT");
}
