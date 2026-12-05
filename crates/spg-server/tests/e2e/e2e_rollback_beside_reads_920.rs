//! 9.2.0 — a ROLLBACK does not wait for a long read, as in PostgreSQL
//! 18.6 (29–44 ms). Every ROLLBACK ran with the whole database to itself,
//! even `BEGIN; SELECT 1; ROLLBACK`: it waited for any read in progress
//! (20.8 s beside a cross join), and while it waited held back every new
//! statement of every connection, `pg_cancel_backend` included. A
//! transaction that wrote nothing now ends next to readers, and one that
//! wrote rows ends next to readers once it has taken back those rows.
//!
//! The long read is a cross join: `pg_sleep` holds no read of the
//! database, so a writer never waits for it.

use std::net::TcpStream;
use std::time::{Duration, Instant};

use crate::e2e_maintenance_yields_920::{ANSWER_WITHIN, answered, cancel, connect, run, server};
use crate::e2e_query_cancel::{send_query, unique_tmpdir};

const LONG_READ: &str =
    "SELECT count(*) FROM generate_series(1, 6000) a, generate_series(1, 6000) b";

/// `sql` fails, within [`ANSWER_WITHIN`].
fn fails(s: &mut TcpStream, sql: &str) -> String {
    let t = Instant::now();
    eprintln!("running {sql}");
    let e = run(s, sql).expect_err(sql);
    assert!(t.elapsed() < ANSWER_WITHIN, "{sql} took {:?}", t.elapsed());
    e
}

fn start(long: &mut TcpStream) {
    send_query(long, LONG_READ);
    std::thread::sleep(Duration::from_secs(1));
}

#[test]
fn transactions_end_uncommitted_during_a_long_read() {
    let (_child, addr, _) = server(&unique_tmpdir("rbbeside"));
    let (mut long, long_pid) = connect(&addr, Duration::from_secs(300));
    let (mut a, _) = connect(&addr, ANSWER_WITHIN);
    for sql in [
        "CREATE TABLE w(a int PRIMARY KEY)",
        "CREATE TABLE wk(a int)",
        "INSERT INTO w VALUES (100), (200)",
    ] {
        answered(&mut a, sql);
    }
    start(&mut long);

    // a transaction that only read
    for end in ["ROLLBACK", "ABORT", "COMMIT"] {
        answered(&mut a, "BEGIN");
        assert_eq!(answered(&mut a, "SELECT 1"), "1");
        answered(&mut a, end);
    }
    // one that wrote rows, new ones and ones that were there before
    for sql in [
        "BEGIN",
        "INSERT INTO w VALUES (1)",
        "UPDATE w SET a = 101 WHERE a = 100",
        "DELETE FROM w WHERE a = 200",
        "INSERT INTO wk VALUES (1)",
        "ROLLBACK",
    ] {
        answered(&mut a, sql);
    }
    // one a failed statement aborted, ended by ROLLBACK and by COMMIT
    for end in ["ROLLBACK", "COMMIT"] {
        answered(&mut a, "BEGIN");
        answered(&mut a, "INSERT INTO w VALUES (2)");
        let e = fails(&mut a, "SELECT 1 / 0");
        assert!(e.contains("22012"), "{e}");
        answered(&mut a, end);
    }
    // ROLLBACK outside a transaction
    answered(&mut a, "ROLLBACK");
    let rows = "SELECT string_agg(a::text, ',' ORDER BY a) FROM w";
    assert_eq!(answered(&mut a, rows), "100,200");
    assert_eq!(answered(&mut a, "SELECT count(*) FROM wk"), "0");
    // the rows it took back are free for the next writer
    answered(&mut a, "UPDATE w SET a = 201 WHERE a = 200");
    answered(&mut a, "INSERT INTO w VALUES (1)");
    cancel(&mut long, long_pid, &mut a);
    assert_eq!(answered(&mut a, rows), "1,100,201");
}

/// Transaction A open, a long read running, B takes back what it wrote
/// beside it (rows of a keyed and of a keyless table), A commits; a
/// `kill -9` brings back what the live server answered.
#[test]
fn rollbacks_beside_a_long_read_survive_a_crash() {
    let dir = unique_tmpdir("rbbeside-crash");
    let (mut child, addr, _) = server(&dir);
    let (mut long, long_pid) = connect(&addr, Duration::from_secs(300));
    let (mut a, _) = connect(&addr, ANSWER_WITHIN);
    let (mut b, _) = connect(&addr, ANSWER_WITHIN);
    for sql in [
        "CREATE TABLE w(a int PRIMARY KEY, v text)",
        "CREATE TABLE wk(a int, v text)",
        "CREATE TABLE ws(id serial, a int)",
        "INSERT INTO w VALUES (1, 'one'), (2, 'two'), (3, 'three')",
        "INSERT INTO wk VALUES (1, 'one'), (2, 'two')",
        "INSERT INTO ws(a) VALUES (1)",
    ] {
        answered(&mut a, sql);
    }
    start(&mut long);
    for sql in [
        "BEGIN",
        "INSERT INTO w VALUES (10, 'a')",
        "UPDATE w SET v = 'a' WHERE a = 1",
        "INSERT INTO wk VALUES (10, 'a')",
    ] {
        answered(&mut a, sql);
    }
    for sql in [
        "BEGIN",
        "INSERT INTO w VALUES (20, 'b')",
        "UPDATE w SET v = 'b' WHERE a = 2",
        "DELETE FROM w WHERE a = 3",
        "INSERT INTO wk VALUES (20, 'b'), (2, 'two')",
        "ROLLBACK",
    ] {
        answered(&mut b, sql);
    }
    // what B released is B's no longer
    answered(&mut b, "UPDATE w SET v = 'b2' WHERE a = 3");
    answered(&mut b, "BEGIN");
    answered(&mut b, "INSERT INTO wk VALUES (21, 'b')");
    let e = fails(&mut b, "INSERT INTO w VALUES (2, 'dup')");
    assert!(e.contains("23505"), "{e}");
    answered(&mut b, "ROLLBACK");
    answered(&mut a, "COMMIT");
    cancel(&mut long, long_pid, &mut a);
    // a serial number a rolled-back transaction drew is not drawn again
    for sql in [
        "BEGIN",
        "INSERT INTO ws(a) VALUES (2)",
        "ROLLBACK",
        "INSERT INTO ws(a) VALUES (3)",
    ] {
        answered(&mut b, sql);
    }
    let reads = [
        "SELECT string_agg(a || '|' || v, ',' ORDER BY a) FROM w",
        "SELECT string_agg(a || '|' || v, ',' ORDER BY a, v) FROM wk",
        "SELECT string_agg(id || '|' || a, ',' ORDER BY id) FROM ws",
    ];
    let live: Vec<String> = reads.iter().map(|r| answered(&mut a, r)).collect();
    assert_eq!(
        live,
        ["1|a,2|two,3|b2,10|a", "1|one,2|two,10|a", "1|1,3|3"],
        "as PostgreSQL 18.6 answers"
    );
    drop((a, b, long));
    child.0.kill().expect("kill -9");
    let _ = child.0.wait();
    let (_child, addr, _) = server(&dir);
    let (mut c, _) = connect(&addr, Duration::from_secs(30));
    let after: Vec<String> = reads.iter().map(|r| answered(&mut c, r)).collect();
    assert_eq!(after, live);
}
