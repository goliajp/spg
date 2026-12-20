//! 9.2.0 — the zero date an UPDATE to NULL stores in an indexed and in a
//! unique column: found by the index as by a scan, a duplicate of itself,
//! and kept by recovery after a crash, with and without a checkpoint. The
//! zero dates a loose `NO_ZERO_DATE` session stores through an expression,
//! an explicit `DEFAULT` and an omitted column come back the same after a
//! crash, from a log of rows and from one of statements. Expected answers
//! are MySQL 9.7.4's.

use std::net::TcpStream;
use std::path::Path;

use crate::common;
use crate::e2e_mysql_nonstrict_update_null_920::start as mysql_start;
use crate::e2e_mysql_nonstrict_update_null_920::{crash, rows, update, warned};
use crate::e2e_mysqlwire_query::{auth_open_mode, err_of, exec_ok};
use crate::e2e_table_locks_920::{connect, q, unique_dir};

fn start(dir: &Path, row_redo: &str) -> (common::ChildGuard, TcpStream, TcpStream) {
    let (raw, addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("d.spgdb"))
        .arg("-")
        .arg_path(&dir.join("d.wal"))
        .env("SPG_WAL_ROW_REDO", row_redo)
        .with_pgwire()
        .with_mysqlwire()
        .spawn();
    let guard = common::ChildGuard(raw);
    let my = auth_open_mode(&addrs.mysqlwire.expect("mysql"));
    (guard, my, connect(&addrs.pgwire.expect("pgwire")))
}

/// What each column answers, the indexed and the plain one alike.
fn check(s: &mut TcpStream, when: &str) {
    let all = "SELECT id, d, u, plain, dt FROM z ORDER BY id";
    let zero = "0000-00-00";
    assert_eq!(
        rows(s, all),
        [
            format!("1|{zero}|{zero}|{zero}|{zero} 00:00:00"),
            format!("2|{zero}|2020-01-02|{zero}|{zero} 00:00:00"),
            "3|2020-01-03|2020-01-03|2020-01-03|2020-01-03 00:00:00".to_string(),
        ],
        "{when}"
    );
    for (cond, ids) in [
        ("{} = '0000-00-00'", "1,2"),
        ("{} IS NULL", "1,2"),
        ("{} < '2020-01-03'", "1,2"),
        ("{} = '2020-01-03'", "3"),
        ("{} > '0000-00-00'", "3"),
    ] {
        for col in ["d", "plain", "dt"] {
            let cond = cond.replace("{}", col);
            let found = format!("SELECT GROUP_CONCAT(id ORDER BY id) FROM z WHERE {cond}");
            assert_eq!(rows(s, &found), [ids], "{when}: {cond}");
        }
    }
    let one = rows(s, "SELECT id FROM z WHERE u = '0000-00-00'");
    assert_eq!(one, ["1"], "{when}");
    let dup = (
        1062,
        "23000".to_string(),
        "Duplicate entry '0000-00-00' for key 'z.u'".to_string(),
    );
    let again = "UPDATE z SET u = NULL WHERE id = 2";
    assert_eq!(err_of(s, again), dup, "{when}");
}

#[test]
fn a_zero_date_in_an_index_survives_a_crash_and_a_checkpoint() {
    for row_redo in ["1", "0"] {
        let dir = unique_dir();
        let (guard, mut s, _pg) = start(&dir, row_redo);
        for sql in [
            "CREATE TABLE z (id INT PRIMARY KEY, d DATE NOT NULL, u DATE NOT NULL, \
             plain DATE NOT NULL, dt DATETIME NOT NULL, KEY (d), KEY (dt), UNIQUE (u))",
            "INSERT INTO z VALUES \
             (1, '2020-01-01', '2020-01-01', '2020-01-01', '2020-01-01'), \
             (2, '2020-01-02', '2020-01-02', '2020-01-02', '2020-01-02'), \
             (3, '2020-01-03', '2020-01-03', '2020-01-03', '2020-01-03')",
            "SET sql_mode = ''",
        ] {
            exec_ok(&mut s, sql);
        }
        let set = "UPDATE z SET d = NULL, plain = NULL, dt = NULL WHERE id < 3";
        assert_eq!(update(&mut s, set), (2, 6, 2));
        let set = "UPDATE z SET u = NULL WHERE id = 1";
        assert_eq!(update(&mut s, set), (1, 1, 1));
        assert_eq!(rows(&mut s, "SHOW WARNINGS"), warned(&["u"]));
        check(&mut s, "as written");
        crash(guard);
        let (guard, mut s, mut pg) = start(&dir, row_redo);
        exec_ok(&mut s, "SET sql_mode = ''");
        check(&mut s, "after a crash");
        q(&mut pg, "CHECKPOINT").unwrap();
        crash(guard);
        let (_guard, mut s, _pg) = start(&dir, row_redo);
        exec_ok(&mut s, "SET sql_mode = ''");
        check(&mut s, "after a checkpoint");
    }
}

#[test]
fn a_zero_date_written_through_an_expression_survives_a_crash() {
    for row_redo in ["1", "0"] {
        let dir = unique_dir();
        let (guard, mut s) = mysql_start(&dir, row_redo);
        for sql in [
            "SET sql_mode = ''",
            "CREATE TABLE z (id INT PRIMARY KEY, d DATE)",
            "INSERT INTO z VALUES (1, '0000-00-00')",
            "CREATE TABLE c (id INT PRIMARY KEY, d DATE DEFAULT '0000-00-00')",
            "SET sql_mode = 'NO_ZERO_DATE'",
            "INSERT INTO c VALUES (1, COALESCE((SELECT d FROM z WHERE id = 1)))",
            "INSERT INTO c (id) VALUES (2)",
            "INSERT INTO c VALUES (3, DEFAULT)",
            "INSERT INTO c VALUES (4, '2020-01-01') ON DUPLICATE KEY UPDATE d = DEFAULT",
            "INSERT INTO c VALUES (4, '2020-01-01') ON DUPLICATE KEY UPDATE d = DEFAULT",
        ] {
            exec_ok(&mut s, sql);
        }
        let all = "SELECT id, d FROM c ORDER BY id";
        let zero = "0000-00-00";
        let want: Vec<String> = (1..=4).map(|id| format!("{id}|{zero}")).collect();
        assert_eq!(rows(&mut s, all), want, "row redo {row_redo}");
        crash(guard);
        let (_guard, mut s) = mysql_start(&dir, row_redo);
        assert_eq!(rows(&mut s, all), want, "row redo {row_redo}, recovered");
    }
}
