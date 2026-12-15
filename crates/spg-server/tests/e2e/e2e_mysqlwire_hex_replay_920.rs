//! A write holding a hexadecimal literal of more than eight bytes where a
//! truth value is taken replays after a crash to the rows it left: with
//! parameters bound over either wire protocol, as a CREATE TABLE … AS, under
//! EXPLAIN ANALYZE, and as an UPDATE of the row a cursor is on. The tables
//! have no key, so the log holds statements too, and no file of the database
//! holds the engine's own note of such a literal.

use std::net::TcpStream;
use std::path::{Path, PathBuf};

use crate::common::{ChildGuard, ServerBuilder};
use crate::e2e_error_position_900::{PgMessage, field, open, read_until_ready, run, send_msg};
use crate::e2e_mysqlwire_hex_truth_920::{all_bytes, shown};
use crate::e2e_mysqlwire_query::{
    auth_open_mode_with_db, exec_ok, query_rows, read_packet, write_packet,
};
use crate::e2e_table_locks_920::{ok, unique_dir};

const X9: &str = "x'010203040506070809'";
const READ: &str = "SELECT i FROM t ORDER BY i";

struct Server {
    guard: ChildGuard,
    pgwire: String,
    mysqlwire: String,
    dir: PathBuf,
}

impl Server {
    fn start(dir: &Path) -> Self {
        let (raw, addrs) = ServerBuilder::new()
            .arg_path(&dir.join("d.spgdb"))
            .with_pgwire()
            .with_mysqlwire()
            .spawn();
        Self {
            guard: ChildGuard(raw),
            pgwire: addrs.pgwire.unwrap(),
            mysqlwire: addrs.mysqlwire.unwrap(),
            dir: dir.to_path_buf(),
        }
    }

    /// Killed, its files searched for a note, and started again.
    fn crash(mut self) -> Self {
        self.guard.0.kill().unwrap();
        self.guard.0.wait().unwrap();
        let noted = all_bytes(&self.dir).windows(4).any(|w| w == b"hex:");
        assert!(!noted, "a literal's note reached the disk");
        Self::start(&self.dir)
    }

    fn mysql(&self) -> TcpStream {
        let mut s = auth_open_mode_with_db(&self.mysqlwire, "app");
        exec_ok(&mut s, "SET sql_mode = ''");
        s
    }

    /// A PostgreSQL connection whose session speaks MySQL.
    fn pg(&self) -> TcpStream {
        let mut s = open(&self.pgwire);
        run(&mut s, "SET sql_mode = ''");
        s
    }
}

/// `sql` parsed, bound with `params` as text and executed under one Sync;
/// its error's `SQLSTATE @position`, if it raised one, and whether the
/// statement had been bound by then.
fn bound(s: &mut TcpStream, sql: &str, params: &[&str]) -> Option<String> {
    send_bound(s, sql, params);
    send_msg(s, b'E', b"\0\0\0\0\0");
    send_msg(s, b'S', &[]);
    let msgs = read_until_ready(s);
    let step = if msgs.iter().any(|m| m.ty == b'2') {
        "bound"
    } else {
        "parsed"
    };
    msgs.iter()
        .find(|m| m.ty == b'E')
        .map(|m| format!("{step} {}", refused(m)))
}

fn refused(m: &PgMessage) -> String {
    let code = field(&m.body, b'C').unwrap_or_default();
    format!("{code} @{:?}", field(&m.body, b'P'))
}

fn send_bound(s: &mut TcpStream, sql: &str, params: &[&str]) {
    send_msg(s, b'P', format!("\0{sql}\0\0\0").as_bytes());
    let mut bind = b"\0\0\0\0".to_vec();
    bind.extend_from_slice(&u16::try_from(params.len()).unwrap().to_be_bytes());
    for p in params {
        bind.extend_from_slice(&u32::try_from(p.len()).unwrap().to_be_bytes());
        bind.extend_from_slice(p.as_bytes());
    }
    bind.extend_from_slice(b"\0\0");
    send_msg(s, b'B', &bind);
}

fn fill(s: &mut TcpStream) {
    run(s, "CREATE TABLE t (i int)");
    run(s, "INSERT INTO t VALUES (1), (2), (3)");
}

#[test]
fn a_bound_wide_literal_over_pgwire_replays_after_a_crash() {
    let server = Server::start(&unique_dir());
    let mut s = server.pg();
    fill(&mut s);
    let sql = format!("UPDATE t SET i = i + (NOT {X9}) WHERE i > $1");
    assert_eq!(bound(&mut s, &sql, &["1"]), None);
    run(&mut s, "BEGIN");
    assert_eq!(bound(&mut s, &sql, &["3"]), None);
    run(&mut s, "COMMIT");
    assert_eq!(ok(&mut s, READ), ["1", "3", "5"]);
    let server = server.crash();
    assert_eq!(ok(&mut server.pg(), READ), ["1", "3", "5"]);
}

#[test]
fn a_bound_explain_analyze_write_replays_after_a_crash() {
    let server = Server::start(&unique_dir());
    let mut s = server.pg();
    fill(&mut s);
    let sql = format!("EXPLAIN ANALYZE UPDATE t SET i = i + (NOT {X9}) * 10 WHERE i > $1");
    assert_eq!(bound(&mut s, &sql, &["1"]), None);
    assert_eq!(ok(&mut s, READ), ["1", "12", "13"]);
    let server = server.crash();
    assert_eq!(ok(&mut server.pg(), READ), ["1", "12", "13"]);
}

/// `sql`, which has no parameter, prepared and executed.
fn execute_prepared(s: &mut TcpStream, sql: &str) {
    let mut prepare = vec![0x16];
    prepare.extend_from_slice(sql.as_bytes());
    write_packet(s, 0, &prepare);
    let (_, prepared) = read_packet(s);
    assert_eq!(prepared[0], 0, "{}", String::from_utf8_lossy(&prepared));
    assert_eq!(prepared[5..9], [0; 4], "{sql}");
    let mut execute = vec![0x17];
    execute.extend_from_slice(&prepared[1..5]);
    execute.extend_from_slice(&[0, 1, 0, 0, 0]);
    write_packet(s, 0, &execute);
    let (_, done) = read_packet(s);
    assert_eq!(done[0], 0, "{}", String::from_utf8_lossy(&done));
}

#[test]
fn a_prepared_ctas_with_a_wide_literal_replays_after_a_crash() {
    let server = Server::start(&unique_dir());
    let mut s = server.mysql();
    exec_ok(&mut s, "CREATE TABLE t (i int)");
    exec_ok(&mut s, "INSERT INTO t VALUES (1), (2), (3)");
    let sql = format!("CREATE TABLE u AS SELECT i + (NOT {X9}) AS j FROM t WHERE i > 1");
    execute_prepared(&mut s, &sql);
    let read = "SELECT j FROM u ORDER BY j";
    assert_eq!(shown(&query_rows(&mut s, read)), "3|4");
    let server = server.crash();
    assert_eq!(shown(&query_rows(&mut server.mysql(), read)), "3|4");
}

#[test]
fn a_cursor_update_with_a_wide_literal_replays_after_a_crash() {
    let server = Server::start(&unique_dir());
    let mut s = server.mysql();
    for sql in [
        "CREATE TABLE t (i int)",
        "INSERT INTO t VALUES (1), (2), (3)",
        "BEGIN",
        "DECLARE c CURSOR FOR SELECT i FROM t",
    ] {
        exec_ok(&mut s, sql);
    }
    assert_eq!(shown(&query_rows(&mut s, "FETCH c")), "1");
    let sql = format!("UPDATE t SET i = i + (NOT {X9}) * 10 WHERE CURRENT OF c");
    exec_ok(&mut s, &sql);
    exec_ok(&mut s, "COMMIT");
    assert_eq!(shown(&query_rows(&mut s, READ)), "2|3|11");
    let server = server.crash();
    assert_eq!(shown(&query_rows(&mut server.mysql(), READ)), "2|3|11");
}

/// An error of a bound statement is located in its text past a wide literal
/// as past one of a byte, one of more than sixteen bytes included.
#[test]
fn a_bound_error_position_skips_a_wide_literal() {
    let server = Server::start(&unique_dir());
    let mut s = server.pg();
    run(&mut s, "CREATE TABLE t (i int, d date)");
    run(&mut s, "INSERT INTO t VALUES (1, NULL)");
    let x17 = "x'0102030405060708090a0b0c0d0e0f1011'";
    for wide in [X9, x17] {
        let short = format!("x'{}'", "0".repeat(wide.len() - 3));
        assert_eq!(short.len(), wide.len());
        for sql in [
            "UPDATE t SET i = i + (NOT X) + nofn(i) WHERE i = $1",
            "UPDATE t SET i = i + (NOT X) + 'abc'::int WHERE i = $1",
            "UPDATE t SET d = 'abc', i = i + (NOT X) WHERE i = $1",
        ] {
            let [got, narrow] =
                [wide, short.as_str()].map(|x| bound(&mut s, &sql.replace('X', x), &["1"]));
            let got = got.unwrap();
            assert!(
                got.starts_with("bound") && got.contains("Some"),
                "{wide} {sql}: {got}"
            );
            assert_eq!(Some(got), narrow, "{wide} {sql}");
        }
    }
}

#[test]
fn a_queued_update_points_at_a_column_dropped_after_bind() {
    let server = Server::start(&unique_dir());
    let mut ddl = server.pg();
    fill(&mut ddl);
    assert!(server.dir.join("d.spgdb.wal").is_file());
    let wide = "x'0102030405060708090a0b0c0d0e0f1011'";
    let narrow = format!("x'{}'", "0".repeat(wide.len() - 3));
    for literal in [narrow.as_str(), wide] {
        run(&mut ddl, "ALTER TABLE t ADD COLUMN gone int");
        let mut s = server.pg();
        let sql = format!("UPDATE t SET i = i + (NOT {literal}), gone = $1");
        send_bound(&mut s, &sql, &["1"]);
        send_msg(&mut s, b'S', &[]);
        let bound = read_until_ready(&mut s);
        assert!(bound.iter().any(|m| m.ty == b'2'), "{sql}");
        run(&mut ddl, "ALTER TABLE t DROP COLUMN gone");
        send_msg(&mut s, b'E', b"\0\0\0\0\0");
        send_msg(&mut s, b'S', &[]);
        let msgs = read_until_ready(&mut s);
        let error = msgs.iter().find(|m| m.ty == b'E').expect(&sql);
        assert_eq!(
            field(&error.body, b'C').as_deref(),
            Some("42703"),
            "{sql}: {:?}",
            field(&error.body, b'M')
        );
        let position = sql.find("gone").unwrap() + 1;
        assert_eq!(
            field(&error.body, b'P'),
            Some(position.to_string()),
            "{sql}"
        );
    }
    assert_eq!(ok(&mut ddl, READ), ["1", "2", "3"]);
}
