//! r794 — PG's PreventInTransactionBlock family.
//!
//! Statements whose effect no rollback can undo are refused inside an
//! explicit transaction block with SQLSTATE 25001. PG 18.4 was probed
//! for the exact membership before any of this was written, because the
//! line is not where it looks:
//!
//!   refused   VACUUM (bare, with a table, and VACUUM ANALYZE),
//!             ALTER SYSTEM, CREATE DATABASE,
//!             CREATE INDEX CONCURRENTLY, REINDEX … CONCURRENTLY,
//!             DISCARD ALL, bare CLUSTER
//!   allowed   CLUSTER on an ordinary table, ANALYZE, plain CREATE INDEX, plain REINDEX
//!
//! The allowed half is half the point. Guarding "CREATE INDEX" or "the
//! no-op DDL path" wholesale would have refused statements PG runs
//! quite happily — plain index builds, and the CREATE ROLE / CREATE
//! CAST family that shares SPG's no-op parse route with CREATE
//! DATABASE. Both halves are pinned here for that reason.

use crate::common;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::PathBuf;
use std::time::Duration;

const READ_TIMEOUT: Duration = Duration::from_secs(10);

struct PgMessage {
    ty: u8,
    body: Vec<u8>,
}

fn read_message(s: &mut TcpStream) -> PgMessage {
    let mut header = [0u8; 5];
    s.read_exact(&mut header).expect("header");
    let ty = header[0];
    let len = u32::from_be_bytes([header[1], header[2], header[3], header[4]]) as usize;
    let mut body = vec![0u8; len.saturating_sub(4)];
    if !body.is_empty() {
        s.read_exact(&mut body).expect("body");
    }
    PgMessage { ty, body }
}

fn send_startup(s: &mut TcpStream) {
    let mut body = Vec::new();
    body.extend_from_slice(&196_608_u32.to_be_bytes());
    body.extend_from_slice(b"user\0anyone\0\0");
    let total = u32::try_from(body.len() + 4).unwrap();
    let mut out = Vec::new();
    out.extend_from_slice(&total.to_be_bytes());
    out.extend_from_slice(&body);
    s.write_all(&out).unwrap();
}

fn send_query(s: &mut TcpStream, sql: &str) {
    let mut body = Vec::with_capacity(sql.len() + 1);
    body.extend_from_slice(sql.as_bytes());
    body.push(0);
    let total = u32::try_from(body.len() + 4).unwrap();
    let mut out = Vec::new();
    out.push(b'Q');
    out.extend_from_slice(&total.to_be_bytes());
    out.extend_from_slice(&body);
    s.write_all(&out).unwrap();
}

fn read_until_ready(s: &mut TcpStream) -> Vec<PgMessage> {
    let mut out = Vec::new();
    loop {
        let m = read_message(s);
        let z = m.ty == b'Z';
        out.push(m);
        if z {
            return out;
        }
    }
}

fn open(addr: &str) -> TcpStream {
    let mut s = TcpStream::connect(addr).unwrap();
    s.set_read_timeout(Some(READ_TIMEOUT)).unwrap();
    send_startup(&mut s);
    let _ = read_until_ready(&mut s);
    s
}

fn q(s: &mut TcpStream, sql: &str) -> Vec<PgMessage> {
    send_query(s, sql);
    read_until_ready(s)
}

fn sqlstate(msgs: &[PgMessage]) -> Option<String> {
    let m = msgs.iter().find(|m| m.ty == b'E')?;
    let mut i = 0;
    while i < m.body.len() && m.body[i] != 0 {
        let code = m.body[i];
        let start = i + 1;
        let end = start + m.body[start..].iter().position(|&b| b == 0)?;
        if code == b'C' {
            return Some(String::from_utf8_lossy(&m.body[start..end]).into_owned());
        }
        i = end + 1;
    }
    None
}

fn message(msgs: &[PgMessage]) -> String {
    let Some(m) = msgs.iter().find(|m| m.ty == b'E') else {
        return String::new();
    };
    let mut i = 0;
    while i < m.body.len() && m.body[i] != 0 {
        let code = m.body[i];
        let start = i + 1;
        let Some(rel) = m.body[start..].iter().position(|&b| b == 0) else {
            break;
        };
        let end = start + rel;
        if code == b'M' {
            return String::from_utf8_lossy(&m.body[start..end]).into_owned();
        }
        i = end + 1;
    }
    String::new()
}

fn spawn() -> (common::ChildGuard, common::ServerAddrs) {
    let nanos = crate::common::unique_nanos();
    let dir: PathBuf = crate::common::tmp_base().join(format!("spg-e2e-preventtx-{nanos}"));
    std::fs::create_dir_all(&dir).unwrap();
    let (raw, addrs) = common::ServerBuilder::new()
        .arg_path(&dir.join("spg.db"))
        .with_pgwire()
        .spawn();
    (common::ChildGuard(raw), addrs)
}

#[test]
fn the_family_pg_refuses_is_refused_with_25001() {
    let (_child, addrs) = spawn();
    let mut s = open(addrs.pgwire.as_ref().unwrap());
    q(&mut s, "CREATE TABLE t (id INT)");
    q(&mut s, "CREATE INDEX i ON t(id)");

    for (sql, named) in [
        ("VACUUM t", "VACUUM"),
        ("VACUUM", "VACUUM"),
        ("VACUUM ANALYZE t", "VACUUM"),
        ("ALTER SYSTEM SET work_mem = '5MB'", "ALTER SYSTEM"),
        ("CREATE DATABASE d794", "CREATE DATABASE"),
        (
            "CREATE INDEX CONCURRENTLY j ON t(id)",
            "CREATE INDEX CONCURRENTLY",
        ),
        ("REINDEX INDEX CONCURRENTLY i", "REINDEX CONCURRENTLY"),
        ("DISCARD ALL", "DISCARD ALL"),
        ("CLUSTER", "CLUSTER"),
        ("CLUSTER VERBOSE", "CLUSTER"),
        ("CLUSTER (VERBOSE FALSE)", "CLUSTER"),
    ] {
        q(&mut s, "BEGIN");
        let msgs = q(&mut s, sql);
        assert_eq!(
            sqlstate(&msgs).as_deref(),
            Some("25001"),
            "`{sql}` inside a transaction block must be PG's 25001"
        );
        let m = message(&msgs);
        assert!(
            m == format!("{named} cannot run inside a transaction block"),
            "`{sql}` should name itself as PG does, got: {m}"
        );
        q(&mut s, "ROLLBACK");
    }
}

#[test]
fn the_ones_pg_allows_there_still_run() {
    let (_child, addrs) = spawn();
    let mut s = open(addrs.pgwire.as_ref().unwrap());
    q(&mut s, "CREATE TABLE t (id INT)");
    q(&mut s, "INSERT INTO t VALUES (1)");
    q(&mut s, "CREATE INDEX i ON t(id)");

    for sql in [
        "ANALYZE t",
        "CLUSTER t USING i",
        "CREATE INDEX i2 ON t(id)",
        "REINDEX INDEX i",
        // Shares SPG's no-op parse route with CREATE DATABASE; PG runs
        // it inside a transaction without complaint. (CREATE ROLE is on
        // that route too and PG allows it there — measured, and it even
        // rolls back — but SPG refuses role DDL in a transaction by its
        // own design, which is a separate divergence in the ledger.)
        "CREATE COLLATION c794 (locale = 'C')",
    ] {
        q(&mut s, "BEGIN");
        let msgs = q(&mut s, sql);
        assert_eq!(
            sqlstate(&msgs),
            None,
            "`{sql}` is allowed inside a transaction block, got: {}",
            message(&msgs)
        );
        q(&mut s, "ROLLBACK");
    }
}

#[test]
fn database_wide_cluster_preserves_transaction_error_and_rollback() {
    use crate::e2e_table_locks_920::{ok, q};

    let (_child, addrs) = spawn();
    let mut s = open(addrs.pgwire.as_ref().unwrap());
    ok(&mut s, "CREATE TABLE t (id int PRIMARY KEY)");
    ok(&mut s, "INSERT INTO t VALUES (1)");
    let blocked = "25001 CLUSTER cannot run inside a transaction block";
    for sql in [
        "INSERT INTO t VALUES (2); CLUSTER; INSERT INTO t VALUES (3)",
        "INSERT INTO t VALUES (2); CLUSTER",
    ] {
        assert_eq!(q(&mut s, sql).unwrap_err(), blocked);
        assert_eq!(ok(&mut s, "SELECT id FROM t ORDER BY id"), ["1"]);
    }
    let routine = "DO $$ BEGIN CLUSTER; END $$";
    assert_eq!(
        q(&mut s, routine).unwrap_err(),
        "25001 CLUSTER cannot be executed from a function"
    );
    assert_eq!(
        q(&mut s, &format!("SELECT 1; {routine}")).unwrap_err(),
        blocked
    );
    for sql in ["CLUSTER", routine] {
        assert_eq!(
            q(&mut s, &format!("BEGIN; INSERT INTO t VALUES (2); {sql}")).unwrap_err(),
            blocked
        );
        assert!(q(&mut s, "SELECT 1").unwrap_err().starts_with("25P02 "));
        ok(&mut s, "ROLLBACK");
        assert_eq!(ok(&mut s, "SELECT id FROM t ORDER BY id"), ["1"]);
    }
}

/// Outside a transaction the same statements are unaffected — the guard
/// is about the transaction block, not about the statement.
#[test]
fn autocommit_is_untouched() {
    let (_child, addrs) = spawn();
    let mut s = open(addrs.pgwire.as_ref().unwrap());
    q(&mut s, "CREATE TABLE t (id INT)");
    q(&mut s, "CREATE INDEX i ON t(id)");

    for sql in [
        "VACUUM t",
        "VACUUM",
        "ALTER SYSTEM SET work_mem = '5MB'",
        "CREATE DATABASE d794",
        "CREATE INDEX CONCURRENTLY j ON t(id)",
        "REINDEX INDEX CONCURRENTLY i",
        "DISCARD ALL",
        "CLUSTER",
    ] {
        let msgs = q(&mut s, sql);
        assert_eq!(
            sqlstate(&msgs),
            None,
            "`{sql}` in autocommit must still work, got: {}",
            message(&msgs)
        );
    }
}

/// Whether a statement is "inside a transaction" is a property of the
/// connection issuing it, not of the server.
///
/// `exec_create_user` asked the engine-wide `in_transaction()`, which is
/// true while ANY connection holds a transaction, so an autocommit
/// CREATE USER on one connection was refused because an unrelated
/// connection had a BEGIN outstanding — measured before the fix, and a
/// pooled client provisioning users would have seen it come and go.
/// Fourth time this trap has been sprung in this codebase.
#[test]
fn another_connections_transaction_does_not_block_autocommit_ddl() {
    let (_child, addrs) = spawn();
    let addr = addrs.pgwire.as_ref().unwrap();
    let mut holder = open(addr);
    let mut worker = open(addr);

    q(&mut holder, "BEGIN");

    let created = q(&mut worker, "CREATE USER u794 PASSWORD 'x'");
    assert_eq!(
        sqlstate(&created),
        None,
        "the worker is in autocommit; the holder's transaction is not its business, got: {}",
        message(&created)
    );
    let dropped = q(&mut worker, "DROP USER u794");
    assert_eq!(
        sqlstate(&dropped),
        None,
        "same for DROP USER, got: {}",
        message(&dropped)
    );

    // v7.37 (round 828) — the same-connection arm changed sides. This
    // used to assert the refusal, proving round 794 narrowed the guard
    // rather than removing it. Round 828 removed it on purpose: PG
    // treats roles as ordinary catalog rows, and role DDL now runs in
    // the transaction and rolls back with it. What this arm holds now
    // is the same claim in its PG-faithful form — accepted in the
    // transaction, gone after ROLLBACK. The full matrix lives in
    // e2e_role_tx_round828.
    let accepted = q(&mut holder, "CREATE USER u794b PASSWORD 'x'");
    assert_eq!(
        sqlstate(&accepted),
        None,
        "role DDL runs inside a transaction now, as in PG, got: {}",
        message(&accepted)
    );
    q(&mut holder, "ROLLBACK");
    let after = q(
        &mut holder,
        "SELECT count(*) FROM pg_roles WHERE rolname = 'u794b'",
    );
    let count = after
        .iter()
        .find(|m| m.ty == b'D')
        .map(|m| {
            let len = i32::from_be_bytes([m.body[2], m.body[3], m.body[4], m.body[5]]);
            String::from_utf8_lossy(&m.body[6..6 + len as usize]).into_owned()
        })
        .expect("one count row");
    assert_eq!(count, "0", "and it rolls back with the transaction");
}

/// r806 — `DROP DATABASE` parses at last, and answers the way PG does.
///
/// `CREATE DATABASE` has parsed since v7.14; this did not, so
/// `DROP DATABASE IF EXISTS x` — how every teardown script and
/// pg_dumpall preamble opens — came back as a syntax error, which is the
/// one failure `IF EXISTS` cannot soften. SPG serves a single database,
/// and PG never lets the statement succeed on one either: the name is
/// either unknown or the database you are connected to. Both wordings
/// and both SQLSTATEs were read off PG 18.4 rather than recalled —
/// 3D000 for an unknown name is not the 42P01 an unknown table gets, and
/// a client that branches on the code (create-if-absent bootstraps do)
/// would be misled by the wrong one.
#[test]
fn drop_database_answers_as_pg_does() {
    let (_child, addrs) = spawn();
    let mut s = open(addrs.pgwire.as_ref().unwrap());

    let unknown = q(&mut s, "DROP DATABASE nope806");
    assert_eq!(
        sqlstate(&unknown).as_deref(),
        Some("3D000"),
        "PG 18.4: 3D000 invalid_catalog_name"
    );
    assert_eq!(
        message(&unknown),
        "database \"nope806\" does not exist",
        "and PG's wording, verbatim"
    );

    let skipped = q(&mut s, "DROP DATABASE IF EXISTS nope806");
    assert_eq!(
        sqlstate(&skipped),
        None,
        "IF EXISTS turns it into a notice, got: {}",
        message(&skipped)
    );

    let current = q(&mut s, "DROP DATABASE spg");
    assert_eq!(
        sqlstate(&current).as_deref(),
        Some("55006"),
        "PG 18.4: 55006 object_in_use for the open database"
    );
    assert_eq!(message(&current), "cannot drop the currently open database");
}

/// It belongs to the round-794 family too: PG refuses DROP DATABASE
/// inside a transaction block exactly as it refuses CREATE DATABASE.
#[test]
fn drop_database_is_refused_inside_a_transaction() {
    let (_child, addrs) = spawn();
    let mut s = open(addrs.pgwire.as_ref().unwrap());

    q(&mut s, "BEGIN");
    let msgs = q(&mut s, "DROP DATABASE nope806");
    assert_eq!(sqlstate(&msgs).as_deref(), Some("25001"));
    assert_eq!(
        message(&msgs),
        "DROP DATABASE cannot run inside a transaction block"
    );
    q(&mut s, "ROLLBACK");
}

/// v7.39 — the family's other half. 25001 is "not inside a transaction
/// block"; 25006 is "not inside a READ-ONLY one", and SPG enforced
/// nothing at all: `BEGIN READ ONLY; INSERT …` answered `INSERT 0 1` and
/// committed. `default_transaction_read_only` behaved the same way,
/// while reading back whatever it was given.
///
/// The code and every message were read back from PostgreSQL 18.6 —
/// the SQLSTATE with `\set VERBOSITY verbose`, the wording by running
/// each statement inside `BEGIN READ ONLY`, one per transaction so no
/// error could be attributed to a neighbouring line.
///
/// This lives on the wire because that is where the SQLSTATE exists: the
/// engine returns a message and pgwire derives the code, so an
/// engine-level test cannot see whether a client is told 25006 or
/// something generic.
#[test]
fn a_write_in_a_read_only_transaction_is_refused_with_25006() {
    let (_child, addrs) = spawn();
    let mut s = open(addrs.pgwire.as_ref().unwrap());
    q(&mut s, "CREATE TABLE ro739 (x INT)");
    q(&mut s, "INSERT INTO ro739 VALUES (1)");
    q(&mut s, "CREATE SEQUENCE sq739");

    for (sql, named) in [
        ("INSERT INTO ro739 VALUES (2)", "INSERT"),
        ("UPDATE ro739 SET x = 9", "UPDATE"),
        ("DELETE FROM ro739", "DELETE"),
        ("TRUNCATE ro739", "TRUNCATE TABLE"),
        ("CREATE TABLE t739 (a INT)", "CREATE TABLE"),
        ("DROP TABLE ro739", "DROP TABLE"),
        ("GRANT SELECT ON ro739 TO admin", "GRANT"),
        ("SELECT x FROM ro739 FOR UPDATE", "SELECT FOR UPDATE"),
        // Inside a plain SELECT, so only the sequence path can catch it.
        // PG names the function rather than the statement.
        ("SELECT nextval('sq739')", "nextval()"),
    ] {
        q(&mut s, "BEGIN READ ONLY");
        let msgs = q(&mut s, sql);
        assert_eq!(
            sqlstate(&msgs).as_deref(),
            Some("25006"),
            "`{sql}` in a read-only transaction must be PG's 25006"
        );
        let m = message(&msgs);
        assert!(
            m == format!("cannot execute {named} in a read-only transaction"),
            "`{sql}` should name itself as PG does, got: {m}"
        );
        q(&mut s, "ROLLBACK");
    }

    // And the write really did not happen — the refusal is not cosmetic.
    q(&mut s, "BEGIN READ ONLY");
    q(&mut s, "INSERT INTO ro739 VALUES (2)");
    q(&mut s, "ROLLBACK");
    let msgs = q(&mut s, "SELECT count(*) FROM ro739");
    let count = msgs
        .iter()
        .find(|m| m.ty == b'D')
        .map(|m| String::from_utf8_lossy(&m.body).into_owned())
        .unwrap_or_default();
    assert!(
        count.contains('1') && !count.contains('2'),
        "the refused INSERT must not have landed; the row reads {count:?}"
    );
}
