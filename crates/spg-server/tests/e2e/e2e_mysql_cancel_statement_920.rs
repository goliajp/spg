//! 9.2.0 — a MySQL connection whose running statement is cancelled gets
//! 1317, MySQL 9.7.4's answer to `KILL QUERY`, and goes on. The statement
//! leaves nothing behind; what its transaction did before it stays, and the
//! transaction stays open. `pg_cancel_backend` asks for it here: it raises
//! the flag `KILL QUERY` raises.

use std::net::TcpStream;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::Duration;

use crate::e2e_mysqlwire_query as my;
use crate::e2e_mysqlwire_query::{auth_open_mode, exec_ok, query_rows, query_scalar};
use crate::e2e_mysqlwire_stmt::{read_packet, read_prepare_ok, send_prepare, write_packet};
use crate::e2e_table_locks_920::{connect, ok, unique_dir};

struct Server {
    _guard: crate::common::ChildGuard,
    pg: String,
    my: String,
}

/// One whose background work never waits for the database to be free, which
/// holds back new statements while a long one runs.
fn server() -> Server {
    let (child, addrs) = crate::common::ServerBuilder::new()
        .arg_path(&unique_dir().join("d.spgdb"))
        .env("SPG_AUTOVACUUM", "off")
        .env("SPG_FREEZER_DISABLE", "1")
        .env("SPG_AUTO_ANALYZE_INTERVAL_MS", "0")
        .with_pgwire()
        .with_mysqlwire()
        .spawn();
    Server {
        _guard: crate::common::ChildGuard(child),
        pg: addrs.pgwire.unwrap(),
        my: addrs.mysqlwire.unwrap(),
    }
}

/// How long a statement runs before it is first cancelled: past the reads that
/// come before the loop it is to be stopped in.
const HEAD_START: Duration = Duration::from_millis(1500);
/// Far less than any statement here takes to its end.
const PATIENCE: Duration = Duration::from_secs(60);

/// The reply `s` gets to the statement `send` sends while another connection
/// cancels it again and again: one that comes as the statement starts is
/// forgotten. None is under way any more when this returns.
fn cancelled(server: &Server, s: &mut TcpStream, what: &str, send: impl FnOnce(&mut TcpStream)) {
    let id = query_scalar(s, "SELECT CONNECTION_ID()");
    let answered = Arc::new(AtomicBool::new(false));
    let mut other = connect(&server.pg);
    s.set_read_timeout(Some(PATIENCE)).unwrap();
    send(s);
    let done = Arc::clone(&answered);
    let asking = thread::spawn(move || {
        thread::sleep(HEAD_START);
        while !done.load(Ordering::SeqCst) {
            ok(&mut other, &format!("SELECT pg_cancel_backend({id})"));
            thread::sleep(Duration::from_millis(50));
        }
    });
    let (_, reply) = read_packet(s);
    answered.store(true, Ordering::SeqCst);
    asking.join().unwrap();
    assert_eq!(reply[0], 0xff, "{what} was not stopped: {reply:?}");
    let (errno, state, message) = my::err_parts(&reply);
    assert_eq!(
        (errno, state.as_str(), message.as_str()),
        (1317, "70100", "Query execution was interrupted"),
        "{what}"
    );
}

fn cancelled_query(server: &Server, s: &mut TcpStream, sql: &str) {
    cancelled(server, s, sql, |s| my::send_query(s, sql));
}

/// `t` of `rows` rows, numbered from 0.
fn filled(s: &mut TcpStream, rows: u32) {
    exec_ok(s, "CREATE TABLE t (i INT PRIMARY KEY, h VARCHAR(200))");
    for from in (0..rows).step_by(10_000) {
        let values: Vec<_> = (from..from + 10_000).map(|n| format!("({n},'')")).collect();
        exec_ok(s, &format!("INSERT INTO t VALUES {}", values.join(",")));
    }
}

/// No pair of rows passes, so nothing is kept of the pairs compared.
const JOIN: &str = "SELECT count(*) FROM t a JOIN t b ON a.i + b.i < 0";
/// The rows are read at once; what takes long is what they are grouped by.
const GROUPING: &str = "SELECT count(*) FROM \
    (SELECT sha2(concat(i, repeat('x', 20000)), 512) AS k, count(*) AS n FROM t GROUP BY k) g";
const UPDATE: &str = "UPDATE t SET h = sha2(concat(i, repeat('x', 20000)), 512)";

#[test]
fn a_join_is_cancelled() {
    let server = server();
    let mut s = auth_open_mode(&server.my);
    filled(&mut s, 100_000);
    cancelled_query(&server, &mut s, JOIN);
    assert_eq!(query_scalar(&mut s, "SELECT count(*) FROM t"), "100000");
}

#[test]
fn grouping_is_cancelled() {
    let server = server();
    let mut s = auth_open_mode(&server.my);
    filled(&mut s, 100_000);
    cancelled_query(&server, &mut s, GROUPING);
    assert_eq!(query_scalar(&mut s, "SELECT count(*) FROM t"), "100000");
}

#[test]
fn a_prepared_statement_is_cancelled() {
    let server = server();
    let mut s = auth_open_mode(&server.my);
    filled(&mut s, 100_000);
    send_prepare(&mut s, JOIN);
    let (id, _, _) = read_prepare_ok(&mut s);
    cancelled(&server, &mut s, "a prepared join", |s| {
        let mut execute = vec![0x17];
        execute.extend_from_slice(&id.to_le_bytes());
        execute.extend_from_slice(&[0, 1, 0, 0, 0]);
        write_packet(s, 0, &execute);
    });
    assert_eq!(query_scalar(&mut s, "SELECT count(*) FROM t"), "100000");
}

const WRITTEN: &str = "SELECT count(*) FROM t WHERE h <> ''";

#[test]
fn a_cancelled_update_leaves_its_transaction_open() {
    let server = server();
    let mut s = auth_open_mode(&server.my);
    filled(&mut s, 100_000);
    for (first, begin) in [(-1, "BEGIN"), (-3, "SET autocommit = 0")] {
        exec_ok(&mut s, begin);
        exec_ok(&mut s, &format!("INSERT INTO t VALUES ({first}, '')"));
        cancelled_query(&server, &mut s, UPDATE);
        let mine = format!("SELECT count(*) FROM t WHERE i = {first}");
        assert_eq!(query_scalar(&mut s, &mine), "1", "{begin}");
        assert_eq!(query_scalar(&mut s, WRITTEN), "0", "{begin}");
        exec_ok(&mut s, &format!("INSERT INTO t VALUES ({}, '')", first - 1));
        exec_ok(&mut s, "COMMIT");
        let mut other = auth_open_mode(&server.my);
        let kept = format!(
            "SELECT i FROM t WHERE i IN ({first}, {}) ORDER BY 1",
            first - 1
        );
        let want = [first - 1, first].map(|i| vec![Some(i.to_string())]);
        assert_eq!(query_rows(&mut other, &kept), want, "{begin}");
        assert_eq!(query_scalar(&mut other, WRITTEN), "0", "{begin}");
    }
}
