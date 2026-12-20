//! 9.2.0 — `UPDATE t SET c = NULL` of a NOT NULL column over the MySQL
//! wire: strict mode answers 1048, any other mode stores the type's
//! implicit value and counts a 1048 warning in the OK packet. SPG refused
//! it in both. Expected answers are MySQL 9.7.4's.

use std::net::TcpStream;
use std::path::Path;
use std::time::Duration;

use crate::common;
use crate::e2e_mysqlwire_query::{
    auth_open_mode, err_of, exec_ok, query_rows, read_lenenc, read_lenenc_string, read_packet,
    send_query, spawn, write_packet,
};
use crate::e2e_mysqlwire_stmt::{read_prepare_ok, send_prepare};
use crate::e2e_table_locks_920::unique_dir;

const STRICT: &str = "SET sql_mode = 'STRICT_TRANS_TABLES'";

/// The OK packet's affected rows, warning count and rows matched.
pub(crate) fn read_ok(s: &mut TcpStream) -> (u64, u16, u64) {
    let (affected, warnings, matched, _) = read_counts(s);
    (affected, warnings, matched)
}

/// The same, and the rows its text says were changed.
pub(crate) fn read_counts(s: &mut TcpStream) -> (u64, u16, u64, u64) {
    let (_, p) = read_packet(s);
    assert_eq!(p[0], 0, "{}", String::from_utf8_lossy(&p));
    let (affected, n) = read_lenenc(&p, 1);
    let (_, id) = read_lenenc(&p, 1 + n);
    let at = 1 + n + id + 2;
    let warnings = u16::from_le_bytes([p[at], p[at + 1]]);
    let info = String::from_utf8(read_lenenc_string(&p, at + 2).0).unwrap();
    let matched = info.strip_prefix("Rows matched: ").unwrap();
    let (matched, changed) = matched.split_once("  Changed: ").unwrap();
    let changed = changed.split(' ').next().unwrap().parse().unwrap();
    assert!(info.ends_with(&format!("Warnings: {warnings}")), "{info}");
    (affected, warnings, matched.parse().unwrap(), changed)
}

pub(crate) fn update(s: &mut TcpStream, sql: &str) -> (u64, u16, u64) {
    send_query(s, sql);
    read_ok(s)
}

fn execute_with_null(s: &mut TcpStream, id: u32) {
    let mut p = vec![0x17];
    p.extend_from_slice(&id.to_le_bytes());
    p.extend_from_slice(&[0, 1, 0, 0, 0]);
    // one parameter, NULL in the bitmap and by its type
    p.extend_from_slice(&[1, 1, 0x06, 0]);
    write_packet(s, 0, &p);
}

pub(crate) fn rows(s: &mut TcpStream, sql: &str) -> Vec<String> {
    (query_rows(s, sql).into_iter())
        .map(|r| {
            let cells: Vec<String> = (r.into_iter())
                .map(|c| c.unwrap_or_else(|| "NULL".into()))
                .collect();
            cells.join("|")
        })
        .collect()
}

pub(crate) fn warned(cols: &[&str]) -> Vec<String> {
    (cols.iter())
        .map(|c| format!("Warning|1048|Column '{c}' cannot be null"))
        .collect()
}

fn refused(col: &str) -> (u16, String, String) {
    let message = format!("Column '{col}' cannot be null");
    (1048, "23000".into(), message)
}

fn setup(s: &mut TcpStream) {
    for sql in [
        "CREATE TABLE t (id INT PRIMARY KEY, n INT NOT NULL DEFAULT 5, \
         s VARCHAR(9) NOT NULL DEFAULT 'q', d DATE NOT NULL, u INT)",
        "INSERT INTO t VALUES (1,17,'x','2024-01-01',1),(2,18,'y','2024-01-02',2),\
         (3,19,'z','2024-01-03',3)",
    ] {
        exec_ok(s, sql);
    }
}

const ALL: &str = "SELECT id, n, s, u FROM t ORDER BY id";

#[test]
fn numbers_strings_and_dates_over_both_protocols() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode(&addr);
    setup(&mut s);
    exec_ok(&mut s, STRICT);
    let dates = "SELECT d FROM t ORDER BY id";
    for c in ["n", "s", "d"] {
        assert_eq!(
            err_of(&mut s, &format!("UPDATE t SET {c} = NULL")),
            refused(c)
        );
        send_prepare(&mut s, &format!("UPDATE t SET {c} = ?"));
        let (id, ..) = read_prepare_ok(&mut s);
        execute_with_null(&mut s, id);
        let (_, p) = read_packet(&mut s);
        assert_eq!(p[0], 0xff, "{c}");
        assert_eq!(u16::from_le_bytes([p[1], p[2]]), 1048, "{c}");
    }
    assert_eq!(rows(&mut s, ALL), ["1|17|x|1", "2|18|y|2", "3|19|z|3"]);
    assert_eq!(
        rows(&mut s, dates),
        ["2024-01-01", "2024-01-02", "2024-01-03"]
    );
    exec_ok(&mut s, "SET sql_mode = ''");
    for c in ["n", "s", "d"] {
        let set = format!("UPDATE t SET {c} = NULL WHERE id = 1");
        assert_eq!(update(&mut s, &set), (1, 1, 1), "{c}");
        assert_eq!(rows(&mut s, "SHOW WARNINGS"), warned(&[c]));
        assert_eq!(update(&mut s, &set), (0, 1, 1), "{c} again");
        assert_eq!(rows(&mut s, "SHOW WARNINGS"), warned(&[c]));
        send_prepare(&mut s, &format!("UPDATE t SET {c} = ? WHERE id < 3"));
        let (id, ..) = read_prepare_ok(&mut s);
        for changed in [1, 0] {
            execute_with_null(&mut s, id);
            assert_eq!(read_ok(&mut s), (changed, 2, 2), "{c} bound");
            assert_eq!(rows(&mut s, "SHOW WARNINGS"), warned(&[c, c]));
        }
    }
    assert_eq!(rows(&mut s, ALL), ["1|0||1", "2|0||2", "3|19|z|3"]);
    let all = "UPDATE t SET n = NULL, s = NULL, d = NULL, u = NULL WHERE id = 3";
    assert_eq!(update(&mut s, all), (1, 3, 1));
    assert_eq!(rows(&mut s, "SHOW WARNINGS"), warned(&["n", "s", "d"]));
    assert_eq!(rows(&mut s, ALL)[2], "3|0||NULL");
    let unset = "SELECT COUNT(*) FROM t WHERE d IS NULL OR n IS NULL OR s IS NULL";
    assert_eq!(rows(&mut s, unset), ["0"]);
}

#[test]
fn only_the_rows_taken_are_warned_of_and_a_failure_writes_none() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode(&addr);
    setup(&mut s);
    exec_ok(&mut s, STRICT);
    let last = "UPDATE t SET n = IF(id = 3, NULL, 50)";
    assert_eq!(err_of(&mut s, last), refused("n"));
    assert_eq!(rows(&mut s, ALL), ["1|17|x|1", "2|18|y|2", "3|19|z|3"]);
    let past = "UPDATE t SET n = IF(id = 1, NULL, 50) ORDER BY id DESC LIMIT 2";
    assert_eq!(update(&mut s, past), (2, 0, 2));
    exec_ok(&mut s, "UPDATE IGNORE t SET n = NULL WHERE id = 2");
    assert_eq!(rows(&mut s, "SHOW WARNINGS"), warned(&["n"]));
    exec_ok(&mut s, "SET sql_mode = ''");
    let two = "UPDATE t SET n = NULL, s = n ORDER BY id DESC LIMIT 2";
    assert_eq!(update(&mut s, two), (2, 2, 2));
    assert_eq!(rows(&mut s, "SHOW WARNINGS"), warned(&["n", "n"]));
    assert_eq!(update(&mut s, two), (0, 2, 2));
    assert_eq!(
        update(&mut s, "UPDATE t SET n = NULL WHERE id = 9"),
        (0, 0, 0)
    );
    assert_eq!(rows(&mut s, ALL), ["1|17|x|1", "2|0|0|2", "3|0|0|3"]);
}

#[test]
fn a_transaction_and_a_wait_for_a_row_warn_once() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode(&addr);
    setup(&mut s);
    exec_ok(&mut s, "SET sql_mode = ''");
    let set = "UPDATE t SET n = NULL, u = n";
    exec_ok(&mut s, "BEGIN");
    assert_eq!(update(&mut s, set), (3, 3, 3));
    assert_eq!(rows(&mut s, "SHOW WARNINGS"), warned(&["n", "n", "n"]));
    exec_ok(&mut s, "ROLLBACK");
    assert_eq!(rows(&mut s, ALL), ["1|17|x|1", "2|18|y|2", "3|19|z|3"]);
    let mut other = auth_open_mode(&addr);
    exec_ok(&mut other, "BEGIN");
    exec_ok(&mut other, "UPDATE t SET s = 'held' WHERE id = 2");
    send_query(&mut s, set);
    s.set_read_timeout(Some(Duration::from_millis(500)))
        .unwrap();
    let early = s.peek(&mut [0u8; 1]);
    assert!(early.is_err(), "the row is locked");
    s.set_read_timeout(Some(Duration::from_secs(60))).unwrap();
    exec_ok(&mut other, "COMMIT");
    assert_eq!(read_ok(&mut s), (3, 3, 3));
    assert_eq!(rows(&mut s, "SHOW WARNINGS"), warned(&["n", "n", "n"]));
    assert_eq!(rows(&mut s, ALL), ["1|0|x|0", "2|0|held|0", "3|0|z|0"]);
}

#[test]
fn a_trigger_and_an_auto_timestamp() {
    let (_guard, addr) = spawn();
    let mut s = auth_open_mode(&addr);
    setup(&mut s);
    for sql in [
        "SET sql_mode = ''",
        "CREATE TABLE c (id INT PRIMARY KEY, n INT NOT NULL, seen INT, \
         ts DATETIME NOT NULL DEFAULT '2001-01-01 00:00:00' ON UPDATE CURRENT_TIMESTAMP)",
        "INSERT INTO c (id, n) VALUES (1, 17), (2, 0)",
        "CREATE TRIGGER c_bu BEFORE UPDATE ON c FOR EACH ROW SET NEW.seen = NEW.n IS NULL",
    ] {
        exec_ok(&mut s, sql);
    }
    let kept = "SELECT id, n, seen, ts = '2001-01-01 00:00:00' FROM c ORDER BY id";
    assert_eq!(update(&mut s, "UPDATE c SET n = NULL"), (2, 2, 2));
    assert_eq!(rows(&mut s, "SHOW WARNINGS"), warned(&["n", "n"]));
    assert_eq!(rows(&mut s, kept), ["1|0|1|0", "2|0|1|1"]);
    exec_ok(&mut s, STRICT);
    assert_eq!(err_of(&mut s, "UPDATE c SET n = NULL"), refused("n"));
    exec_ok(&mut s, "DROP TRIGGER c_bu");
    let repair =
        "CREATE TRIGGER c_bu BEFORE UPDATE ON c FOR EACH ROW SET NEW.n = IFNULL(NEW.n, 42)";
    exec_ok(&mut s, repair);
    assert_eq!(
        update(&mut s, "UPDATE c SET n = NULL WHERE id = 1"),
        (1, 0, 1)
    );
    assert_eq!(rows(&mut s, kept), ["1|42|1|0", "2|0|1|1"]);
    exec_ok(&mut s, "DROP TRIGGER c_bu");
    exec_ok(
        &mut s,
        "CREATE TRIGGER c_bu BEFORE UPDATE ON c FOR EACH ROW SET NEW.n = NULL",
    );
    for mode in [STRICT, "SET sql_mode = ''"] {
        exec_ok(&mut s, mode);
        assert_eq!(err_of(&mut s, "UPDATE c SET seen = 7"), refused("n"));
    }
    assert_eq!(rows(&mut s, kept), ["1|42|1|0", "2|0|1|1"]);
}

/// A server on the database `d` in `dir`, its log as rows or as statements.
pub(crate) fn start(dir: &Path, row_redo: &str) -> (common::ChildGuard, TcpStream) {
    let (raw, addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("d.spgdb"))
        .arg("-")
        .arg_path(&dir.join("d.wal"))
        .env("SPG_WAL_ROW_REDO", row_redo)
        .with_mysqlwire()
        .spawn();
    let guard = common::ChildGuard(raw);
    let s = auth_open_mode(&addrs.mysqlwire.expect("mysqlwire addr"));
    (guard, s)
}

pub(crate) fn crash(mut guard: common::ChildGuard) {
    guard.0.kill().unwrap();
    guard.0.wait().unwrap();
}

#[test]
fn the_stored_values_survive_a_crash() {
    for row_redo in ["1", "0"] {
        let dir = unique_dir();
        let (guard, mut s) = start(&dir, row_redo);
        setup(&mut s);
        let k = "CREATE TABLE k (n INT NOT NULL, s VARCHAR(9) NOT NULL, u INT)";
        exec_ok(&mut s, k);
        exec_ok(&mut s, "INSERT INTO k VALUES (7, 'x', 1)");
        exec_ok(&mut s, "SET sql_mode = ''");
        let set = "UPDATE t SET n = NULL, u = n WHERE id < 3";
        assert_eq!(update(&mut s, set), (2, 2, 2));
        let set = "UPDATE k SET n = NULL, s = NULL, u = n";
        assert_eq!(update(&mut s, set), (1, 2, 1));
        crash(guard);
        let (_guard, mut s) = start(&dir, row_redo);
        let left = ["1|0|x|0", "2|0|y|0", "3|19|z|3"];
        assert_eq!(rows(&mut s, ALL), left, "row redo {row_redo}");
        assert_eq!(rows(&mut s, "SELECT n, s, u FROM k"), ["0||0"]);
    }
}

/// An UPDATE in the log of a release before 9.2.0 replays as that release
/// ran it: each item read the old row, and the auto timestamp was set with
/// no change. The fixture is what the published 9.1.0 server left when
/// killed, run with `SPG_WAL_ROW_REDO=0`, after, in a MySQL session:
///
/// ```text
///   CREATE TABLE r (id INT PRIMARY KEY, n INT NOT NULL, m INT, s VARCHAR(9) NOT NULL,
///                   ts DATETIME NULL ON UPDATE CURRENT_TIMESTAMP)
///   CREATE INDEX r_m ON r (m)
///   INSERT INTO r (id, n, s) VALUES (1, 17, 'x'), (2, 18, 'y'), (3, 19, 'z')
///   CREATE TABLE h (id INT, n INT NOT NULL, m INT)
///   INSERT INTO h VALUES (1, 5, 0)
///   SET sql_mode = ''
///   UPDATE r SET n = n + 1, m = n WHERE id = 1                  m 17
///   UPDATE r SET n = n WHERE id = 2                             ts set
///   UPDATE r SET n = n + 10, m = n ORDER BY id DESC LIMIT 1     m 19
///   UPDATE r SET n = NULL WHERE id = 3                          refused
///   UPDATE h SET n = n + 1, m = n                               m 5
/// ```
#[test]
fn replay_910_mysql_update_null_preserves_committed_results() {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../xtests/upgrade-fixtures/mysql-update-order/910-wal");
    let dir = unique_dir();
    crate::e2e_comments_920::copy_dir(&fixture, &dir);
    let r = "SELECT id, n, m, s, ts IS NULL FROM r ORDER BY id";
    let by_index = "SELECT id FROM r WHERE m = 17";
    let h = "SELECT id, n, m FROM h";
    let (guard, mut s) = start(&dir, "0");
    // what 9.1.0 answered, and answered again from a copy of this log
    assert_eq!(
        rows(&mut s, r),
        ["1|18|17|x|0", "2|18|NULL|y|0", "3|29|19|z|0"]
    );
    assert_eq!(rows(&mut s, by_index), ["1"]);
    assert_eq!(rows(&mut s, h), ["1|6|5"]);
    // what this release writes to the same log replays by its own rule
    exec_ok(&mut s, "SET sql_mode = ''");
    assert_eq!(
        update(&mut s, "UPDATE r SET n = NULL, m = n WHERE id = 3"),
        (1, 1, 1)
    );
    assert_eq!(update(&mut s, "UPDATE h SET n = n + 1, m = n"), (1, 0, 1));
    crash(guard);
    let (_guard, mut s) = start(&dir, "0");
    assert_eq!(
        rows(&mut s, r),
        ["1|18|17|x|0", "2|18|NULL|y|0", "3|0|0|z|0"]
    );
    assert_eq!(rows(&mut s, by_index), ["1"]);
    assert_eq!(rows(&mut s, h), ["1|7|7"]);
}
