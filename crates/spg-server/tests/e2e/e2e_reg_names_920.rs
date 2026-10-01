//! 9.2.0 — a stored reg* value reads as its object is named now.
//!
//! A cell of a `regclass` (`regtype`, `regproc`, …) column read as the name
//! it was written with: after `ALTER TABLE t2 RENAME TO t3` it still said
//! `t2`, off the search path it was not qualified, and once the object was
//! dropped it still named it. PostgreSQL names the oid when the value is
//! read. Expected values are PostgreSQL 18.6's for the same statements;
//! each is read live, after a kill, and after a checkpoint and a kill.

use std::io::{Read, Write};
use std::net::TcpStream;

use crate::e2e_drop_column_920::{across_restarts, one, reconnect, start};
use crate::e2e_table_locks_920::{ok, unique_dir};

/// The first column of the first row `sql` returns over the extended
/// protocol.
fn extended(s: &mut TcpStream, sql: &str) -> String {
    let frame = |out: &mut Vec<u8>, ty: u8, body: &[u8]| {
        out.push(ty);
        out.extend_from_slice(&((body.len() + 4) as u32).to_be_bytes());
        out.extend_from_slice(body);
    };
    let mut parse = vec![0u8];
    parse.extend_from_slice(sql.as_bytes());
    parse.extend_from_slice(&[0, 0, 0]);
    let mut out = Vec::new();
    frame(&mut out, b'P', &parse);
    frame(&mut out, b'B', &[0, 0, 0, 0, 0, 0, 0]);
    frame(&mut out, b'E', &[0, 0, 0, 0, 0]);
    frame(&mut out, b'S', &[]);
    s.write_all(&out).unwrap();
    let mut first = None;
    loop {
        let mut h = [0u8; 5];
        s.read_exact(&mut h).unwrap();
        let len = u32::from_be_bytes([h[1], h[2], h[3], h[4]]) as usize;
        let mut body = vec![0u8; len - 4];
        s.read_exact(&mut body).unwrap();
        match h[0] {
            b'D' if first.is_none() => {
                let n = i32::from_be_bytes([body[2], body[3], body[4], body[5]]) as usize;
                first = Some(String::from_utf8(body[6..6 + n].to_vec()).unwrap());
            }
            b'E' => panic!("{sql}: {}", String::from_utf8_lossy(&body)),
            b'Z' => return first.unwrap(),
            _ => {}
        }
    }
}

#[test]
fn a_stored_object_identifier_reads_as_its_object_is_named_now() {
    let dir = unique_dir();
    let (child, mut s) = start(&dir);
    for sql in [
        "CREATE TABLE t2 (x int)",
        "CREATE TYPE e71 AS ENUM ('a')",
        "CREATE FUNCTION f71(int) RETURNS int LANGUAGE sql AS 'SELECT $1'",
        "CREATE TEXT SEARCH CONFIGURATION c71 (COPY = english)",
        "CREATE TABLE t (c regclass, ty regtype, p regproc, pr regprocedure, cf regconfig)",
        "INSERT INTO t VALUES ('t2', 'e71', 'f71', 'f71(int)', 'c71')",
        "ALTER TABLE t2 RENAME TO t3",
        "ALTER TYPE e71 RENAME TO e71r",
        "ALTER FUNCTION f71(int) RENAME TO f71r",
        "ALTER TEXT SEARCH CONFIGURATION c71 RENAME TO c71r",
    ] {
        ok(&mut s, sql);
    }
    let mut child = across_restarts(&dir, child, |s| {
        for (sql, want) in [
            ("SELECT * FROM t", "t3|e71r|f71r|f71r(integer)|c71r"),
            (
                "SELECT c::text, ty::text, pr::text FROM t",
                "t3|e71r|f71r(integer)",
            ),
            (
                "SELECT c || '!', format('%s', c), string_agg(c::text, ','), to_json(c) \
                 FROM t GROUP BY c",
                "t3!|t3|t3|\"t3\"",
            ),
            ("SELECT ROW(c, ty) FROM t", "(t3,e71r)"),
        ] {
            assert_eq!(one(s, sql), want, "{sql}");
        }
    });
    let mut s = reconnect(&dir);
    ok(&mut s, "CREATE TABLE tc AS SELECT c, c::text AS ct FROM t");
    ok(&mut s, "ALTER TABLE t3 RENAME TO t4");
    // a statement over the extended protocol names it as of its own start
    assert_eq!(extended(&mut s, "SELECT c FROM t"), "t4");
    assert_eq!(one(&mut s, "SELECT c, ct FROM tc"), "t4|t3");
    ok(&mut s, "CREATE SCHEMA s71b");
    ok(&mut s, "ALTER TABLE t4 SET SCHEMA s71b");
    assert_eq!(one(&mut s, "SELECT c FROM t"), "s71b.t4");
    ok(&mut s, "SET search_path = s71b, public");
    assert_eq!(one(&mut s, "SELECT c FROM t"), "t4");
    ok(&mut s, "RESET search_path");
    ok(&mut s, "DROP TABLE s71b.t4");
    ok(&mut s, "DROP FUNCTION f71r(int)");
    // gone, it reads as its number
    assert_eq!(
        one(
            &mut s,
            "SELECT c::oid::text = c::text, p::oid::text = p::text FROM t"
        ),
        "t|t"
    );
    child.kill().unwrap();
    child.wait().unwrap();
}

/// The only reg* columns are ones added to, or retyped in, a table that
/// was made without one.
#[test]
fn a_column_added_or_retyped_later_reads_as_its_object_is_named_now() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE TABLE a (x int)",
        "CREATE TABLE b2 (y int)",
        "ALTER TABLE a ADD COLUMN c regclass",
        "INSERT INTO a VALUES (1, 'b2')",
        "ALTER TABLE b2 RENAME TO b3",
    ] {
        ok(&mut s, sql);
    }
    assert_eq!(one(&mut s, "SELECT c FROM a"), "b3");
    let (mut child2, mut s2) = start(&unique_dir());
    for sql in [
        "CREATE TABLE b3 (y int)",
        "CREATE TABLE a2 (c oid)",
        "INSERT INTO a2 VALUES ('b3'::regclass::oid)",
        "ALTER TABLE a2 ALTER COLUMN c TYPE regclass USING c::regclass",
        "ALTER TABLE b3 RENAME TO b4",
    ] {
        ok(&mut s2, sql);
    }
    assert_eq!(one(&mut s2, "SELECT c FROM a2"), "b4");
    // a text column keeps the name the value read as when it was written
    ok(&mut s2, "CREATE TABLE tt (x text)");
    ok(&mut s2, "INSERT INTO tt SELECT c FROM a2");
    ok(&mut s2, "ALTER TABLE b4 RENAME TO b5");
    assert_eq!(one(&mut s2, "SELECT x FROM tt"), "b4");
    let (mut child3, mut s3) = start(&unique_dir());
    ok(&mut s3, "CREATE TABLE b2 (y int)");
    ok(&mut s3, "CREATE TABLE x AS SELECT 'b2'::regclass AS c");
    ok(&mut s3, "ALTER TABLE b2 RENAME TO b3");
    assert_eq!(one(&mut s3, "SELECT c FROM x"), "b3");
    for c in [&mut child, &mut child2, &mut child3] {
        c.kill().unwrap();
        c.wait().unwrap();
    }
}

/// A statement over the server's own protocol, its rows.
fn native(s: &mut TcpStream, sql: &str) -> Vec<Vec<spg_wire::WireValue>> {
    let mut out = Vec::new();
    spg_wire::encode(&spg_wire::build_query(sql), &mut out).unwrap();
    s.write_all(&out).unwrap();
    let mut rows = Vec::new();
    loop {
        let mut header = [0u8; spg_wire::FRAME_HEADER_LEN];
        s.read_exact(&mut header).unwrap();
        let len = u32::from_le_bytes([header[0], header[1], header[2], header[3]]) as usize;
        let op = spg_wire::Op::from_byte(header[4]).unwrap();
        let mut payload = vec![0u8; len];
        s.read_exact(&mut payload).unwrap();
        let f = spg_wire::Frame { op, payload };
        match f.op {
            spg_wire::Op::DataRow => rows.push(spg_wire::parse_data_row(&f).unwrap()),
            spg_wire::Op::DataRowBatch => rows.extend(spg_wire::parse_data_row_batch(&f).unwrap()),
            spg_wire::Op::CommandComplete => return rows,
            spg_wire::Op::ErrorResponse => {
                panic!("{sql}: {:?}", spg_wire::parse_error_response(&f))
            }
            _ => {}
        }
    }
}

/// The server's own protocol writes a result out after the engine is let go.
#[test]
fn the_native_protocol_reads_it_as_named_now() {
    let dir = unique_dir();
    let (mut child, addrs) = crate::common::ServerBuilder::new()
        .arg_path(&dir.join("d.spgdb"))
        .arg("-")
        .arg_path(&dir.join("d.wal"))
        .spawn();
    let mut s = crate::common::connect_to(&addrs.native);
    for sql in [
        "CREATE TABLE t2 (x int)",
        "CREATE TABLE t (c regclass)",
        "INSERT INTO t VALUES ('t2')",
        "ALTER TABLE t2 RENAME TO t3",
    ] {
        native(&mut s, sql);
    }
    let rows = native(&mut s, "SELECT c FROM t");
    assert_eq!(rows, vec![vec![spg_wire::WireValue::Text("t3".into())]]);
    child.kill().unwrap();
    child.wait().unwrap();
}

/// Against text a reg* value is its oid when the text is a number (`c =
/// '1259'` is `pg_class` on PostgreSQL) and its name as of now otherwise.
#[test]
fn a_stored_object_identifier_compares_with_text_by_oid_or_by_its_name_now() {
    let dir = unique_dir();
    let (mut child, mut s) = start(&dir);
    for sql in [
        "CREATE TABLE t2 (x int)",
        "CREATE TABLE t (c regclass)",
        "INSERT INTO t VALUES ('pg_class'), ('t2')",
    ] {
        ok(&mut s, sql);
    }
    for (sql, want) in [
        ("SELECT count(*) FROM t WHERE c = '1259'", "1"),
        ("SELECT count(*) FROM t WHERE c < '2000'", "1"),
        (
            "SELECT count(*) FROM t WHERE c IN ('pg_class', 'pg_type')",
            "1",
        ),
    ] {
        assert_eq!(one(&mut s, sql), want, "{sql}");
    }
    ok(&mut s, "ALTER TABLE t2 RENAME TO t3");
    assert_eq!(one(&mut s, "SELECT count(*) FROM t WHERE c IN ('t3')"), "1");
    child.kill().unwrap();
    child.wait().unwrap();
}
